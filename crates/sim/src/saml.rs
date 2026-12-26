//! A tenant's SAML IdP, in process and controllable by actions. Its signing
//! keys and certificates are drawn from the world's entropy, its assertions
//! are dated on the virtual clock, and it is the source of truth for who its
//! users are and which groups they're in.
//!
//! A tenant declares it as a SAML sign-in provider with inline metadata, so
//! its identity includes the signing certificate: rotating the key refuses
//! sign-ins until a deployment carries the new metadata, and then ends the
//! sessions through the old identity. A session through it is accepted by
//! every tenant that declares the same identity, each within its own
//! `max_session_age`, and holds only that provider's entries there.
#![expect(
    clippy::disallowed_types,
    reason = "the key cache lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::Method;
use mttx_domain::EntropyRng;
use mttx_testkit::TestRequest;
use saml::{
    Attribute, AuthnContextClassRef, Binding, C14nAlgorithm, ConsumeAuthnRequest, Endpoint,
    IdentityProvider, IdentityProviderConfig, IdpAssertionSigning, IdpLogoutSigning,
    IdpLogoutWantSigned, IssueResponse, KeyPair, NameId, NameIdFormat, PeerCryptoPolicy,
    SpDescriptor, SsoResponseDispatch, WireDirection, X509Certificate, decode_wire,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, Extras, Role};
use crate::seams::{SimEntropy, splitmix};
use crate::trial::Prng;
use crate::world::{Ctx, Failure, Outcome, PUBLIC_URL, Reply, SESSION_COOKIE, World};

/// The IdP's entity ID, which every assertion's `Issuer` names.
pub const IDP_ENTITY_ID: &str = "https://saml.example.test/idp";
/// Where the server sends the browser with its `AuthnRequest`.
pub const IDP_SSO_URL: &str = "https://saml.example.test/sso";
/// The provider's `id` in every tenant that declares it.
const PROVIDER_ID: &str = "saml";
/// Entra's group claim, which entries narrow by.
const GROUPS_CLAIM: &str = "http://schemas.microsoft.com/ws/2008/06/identity/claims/groups";
/// The IdP rotates its key at most this many times in a trial.
const MAX_GENERATION: u32 = 2;
/// Sessions the model keeps probing; older ones are forgotten.
const MAX_SESSIONS: usize = 4;
/// The server provider's default `max_session_age`.
const DEFAULT_MAX_AGE: i64 = 12 * 3600;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn system_time(unix: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(u64::try_from(unix).unwrap_or(0))
}

/// A group the IdP puts its users in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamlGroup {
    Admins,
    Staff,
}

impl SamlGroup {
    const ALL: [SamlGroup; 2] = [SamlGroup::Admins, SamlGroup::Staff];

    fn name(self) -> &'static str {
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
    const ALL: [SamlAge; 4] = [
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

    fn config(self) -> Option<&'static str> {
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

/// What else happens around a SAML sign-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamlTwist {
    #[default]
    None,
    /// After it's accepted, the same response is posted again to another replica.
    Replay,
    /// The IdP answers with a transient NameID.
    Transient,
    /// The assertion is changed after signing.
    Tampered,
    /// The response isn't a SAML response at all.
    Garbage,
    /// The assertion is signed by a key the metadata doesn't carry.
    ForeignKey,
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SamlAction {
    /// Sign in at `/login/:tenant` through the tenant's SAML provider.
    SignIn {
        actor: Actor,
        tenant: usize,
        replica: usize,
        #[serde(default)]
        twist: SamlTwist,
    },
    /// Post the last accepted response again, later.
    ReplayLast { replica: usize },
    /// The IdP signs with a new key from now on.
    RotateKey,
    /// The IdP refuses the user's sign-ins.
    RemoveUser { actor: Actor },
    /// The IdP knows the user again.
    RestoreUser { actor: Actor },
    /// The IdP adds the user to a group, or removes them from it.
    ToggleGroup { actor: Actor, group: SamlGroup },
}

/// One generation of the IdP: its signing key and the metadata naming it.
struct IdpKey {
    idp: IdentityProvider,
    metadata: String,
}

/// A session a SAML sign-in created, with what the IdP asserted then.
#[derive(Clone, Debug)]
pub(crate) struct SamlSession {
    pub(crate) actor: Actor,
    pub(crate) secret: String,
    /// The tenant whose start URL signed it in.
    pub(crate) origin: usize,
    /// The key generation whose identity it came through.
    pub(crate) key: u32,
    pub(crate) signed_in_at: i64,
    pub(crate) groups: BTreeSet<SamlGroup>,
}

/// A response the server accepted, kept to replay.
#[derive(Clone, Debug)]
struct Accepted {
    response: String,
    relay_state: String,
    binding: String,
}

/// This module's part of a world.
pub(crate) struct SamlWorld {
    key_seed: u64,
    keys: Mutex<BTreeMap<u32, Arc<IdpKey>>>,
    sp: Option<SpDescriptor>,
    generation: u32,
    removed: BTreeSet<Actor>,
    groups: BTreeMap<Actor, BTreeSet<SamlGroup>>,
    pub(crate) sessions: Vec<SamlSession>,
    last: Option<Accepted>,
}

impl SamlWorld {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let mut seed = [0_u8; 8];
        ctx.entropy.fill_bytes(&mut seed);
        Self {
            key_seed: u64::from_le_bytes(seed),
            keys: Mutex::new(BTreeMap::new()),
            sp: None,
            generation: 0,
            removed: BTreeSet::new(),
            groups: BTreeMap::from([
                (
                    Actor::Alice,
                    BTreeSet::from([SamlGroup::Admins, SamlGroup::Staff]),
                ),
                (Actor::Bob, BTreeSet::from([SamlGroup::Staff])),
                (Actor::Mallory, BTreeSet::new()),
            ]),
            sessions: Vec::new(),
            last: None,
        }
    }

    /// The IdP with key `generation`, generated on first use from a seed drawn
    /// when the world was built, so it doesn't depend on when it's first needed.
    fn key(&self, generation: u32) -> Result<Arc<IdpKey>, String> {
        if let Some(found) = lock(&self.keys).get(&generation) {
            return Ok(Arc::clone(found));
        }
        let entropy = SimEntropy::new(self.key_seed ^ splitmix(u64::from(generation) + 1));
        let mut rng = EntropyRng::new(&entropy);
        let private = apple_certs::PrivateKey::generate_rsa_2048(&mut rng)
            .map_err(|error| error.to_string())?;
        let certificate = apple_certs::Certificate::self_signed_ca(
            &mut rng,
            &private,
            "Simulated SAML IdP",
            1_700_000_000,
            4_000_000_000,
        )
        .map_err(|error| error.to_string())?;
        let der = private.to_pkcs8_der().map_err(|error| error.to_string())?;
        let signing_key = KeyPair::from_pkcs8_der(&der)
            .and_then(|pair| {
                pair.with_certificate(X509Certificate::from_der(certificate.to_der())?)
            })
            .map_err(|error| error.to_string())?;
        let idp = IdentityProvider::new(IdentityProviderConfig {
            entity_id: IDP_ENTITY_ID.to_owned(),
            sso: vec![
                Endpoint::post(IDP_SSO_URL, 0, true),
                Endpoint::redirect(IDP_SSO_URL, 1, false),
            ],
            slo: vec![],
            artifact_resolution: vec![],
            supported_name_id_formats: vec![NameIdFormat::EmailAddress, NameIdFormat::Transient],
            default_name_id_format: NameIdFormat::EmailAddress,
            signing_key,
            decryption_key: None,
            want_authn_requests_signed: false,
            assertion_signing: IdpAssertionSigning {
                sign_responses: false,
                sign_assertions: true,
            },
            encrypt_assertions_when_possible: false,
            logout_signing: IdpLogoutSigning::default(),
            logout_want_signed: IdpLogoutWantSigned::default(),
            default_session_duration: Duration::from_hours(1),
            max_authn_request_age: IdentityProviderConfig::DEFAULT_MAX_AUTHN_REQUEST_AGE,
            default_peer_crypto_policy: PeerCryptoPolicy::strong_defaults(),
            verifier: None,
            outbound_signature_algorithm: saml::SignatureAlgorithm::RsaSha256,
            outbound_digest_algorithm: saml::DigestAlgorithm::Sha256,
            outbound_c14n: C14nAlgorithm::ExclusiveCanonical,
            outbound_data_encryption_algorithm: saml::DataEncryptionAlgorithm::Aes256Gcm,
            outbound_key_transport_algorithm: saml::KeyTransportAlgorithm::RsaOaep,
        })
        .map_err(|error| error.to_string())?;
        let metadata = idp.metadata_xml(false).map_err(|error| error.to_string())?;
        let key = Arc::new(IdpKey { idp, metadata });
        lock(&self.keys).insert(generation, Arc::clone(&key));
        Ok(key)
    }
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "saml-signed-in",
    "saml-replay-refused",
    "saml-transient-refused",
    "saml-session-allowed",
];

/// The SAML grant of a tenant's active configuration.
fn active_grant(world: &World, tenant: usize) -> Option<SamlGrant> {
    let model = &world.tenants[tenant];
    model
        .active
        .and_then(|version| model.deployment(version))
        .and_then(|deployment| deployment.extras.saml.clone())
}

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    let tenants = world.tenants.len();
    if tenants == 0 {
        return None;
    }
    let granted: Vec<usize> = (0..tenants)
        .filter(|&tenant| active_grant(world, tenant).is_some())
        .collect();
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(world.replicas());
    let roll = prng.below(100);
    let sign_in = |prng: &mut Prng| {
        let tenant = if !granted.is_empty() && prng.chance(85) {
            prng.pick(&granted)
        } else {
            prng.below(tenants)
        };
        let twist = match prng.below(100) {
            0..=44 => SamlTwist::None,
            45..=59 => SamlTwist::Replay,
            60..=71 => SamlTwist::Transient,
            72..=80 => SamlTwist::Tampered,
            81..=88 => SamlTwist::Garbage,
            _ => SamlTwist::ForeignKey,
        };
        SamlAction::SignIn {
            actor,
            tenant,
            replica,
            twist,
        }
    };
    if granted.is_empty() && world.saml.sessions.is_empty() {
        return (roll < 20).then(|| Action::Saml(sign_in(prng)));
    }
    Some(Action::Saml(match roll {
        0..=54 => sign_in(prng),
        55..=63 if world.saml.last.is_some() => SamlAction::ReplayLast { replica },
        64..=69 if world.saml.generation < MAX_GENERATION => SamlAction::RotateKey,
        70..=78 => SamlAction::RemoveUser { actor },
        79..=88 => SamlAction::RestoreUser { actor },
        89..=99 => SamlAction::ToggleGroup {
            actor,
            group: prng.pick(&SamlGroup::ALL),
        },
        _ => sign_in(prng),
    }))
}

/// Draws the SAML part of a generated configuration for `tenant`.
pub(crate) fn generate_extras(prng: &mut Prng, world: &World, _tenant: usize, extras: &mut Extras) {
    if !prng.chance(20) {
        return;
    }
    let generation = world.saml.generation;
    let key = if generation > 0 && prng.chance(15) {
        generation - 1
    } else {
        generation
    };
    let mut entries = Vec::new();
    for _ in 0..1 + prng.below(3) {
        let actor = prng.pick(&Actor::ALL);
        let matches = match prng.below(4) {
            0 => SamlMatch::Email(actor),
            1 => SamlMatch::Subject(actor),
            2 => SamlMatch::Group(prng.pick(&SamlGroup::ALL)),
            _ => SamlMatch::Domain,
        };
        entries.push(SamlEntry {
            matches,
            role: prng.pick(&[Role::Administrator, Role::SelfEnrollment]),
        });
    }
    extras.saml = Some(SamlGrant {
        key,
        max_age: prng.pick(&SamlAge::ALL),
        entries,
    });
}

/// Adds this module's part of a generated configuration: the SAML provider
/// with the IdP's metadata for the grant's key, and its access entries.
pub(crate) fn extend_config(world: &World, _tenant: &str, extras: &Extras, config: &mut Value) {
    let Some(grant) = &extras.saml else {
        return;
    };
    let metadata = world
        .saml
        .key(grant.key)
        .map(|key| key.metadata.clone())
        .unwrap_or_default();
    let tenant = &mut config["tenant"];
    let mut provider = json!({
        "id": PROVIDER_ID,
        "name": "Acme SAML",
        "saml": { "metadata": metadata },
    });
    if let Some(age) = grant.max_age.config() {
        provider["max_session_age"] = json!(age);
    }
    let mut providers = tenant
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    providers.push(provider);
    let mut access = tenant
        .get("access")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for entry in &grant.entries {
        let mut value = json!({ "provider": PROVIDER_ID, "role": entry.role.name() });
        match entry.matches {
            SamlMatch::Email(actor) => value["email"] = json!(actor.email()),
            SamlMatch::Subject(actor) => value["subject"] = json!(actor.email()),
            SamlMatch::Group(group) => value["claims"] = json!({ GROUPS_CLAIM: group.name() }),
            SamlMatch::Domain => value["email_domain"] = json!("example.test"),
        }
        access.push(value);
    }
    tenant["providers"] = Value::Array(providers);
    tenant["access"] = Value::Array(access);
}

/// The roles a grant gives a person the IdP asserted with `groups`.
fn granted_roles(grant: &SamlGrant, actor: Actor, groups: &BTreeSet<SamlGroup>) -> Vec<Role> {
    grant
        .entries
        .iter()
        .filter(|entry| match entry.matches {
            SamlMatch::Email(named) | SamlMatch::Subject(named) => named == actor,
            SamlMatch::Group(group) => groups.contains(&group),
            SamlMatch::Domain => true,
        })
        .map(|entry| entry.role)
        .collect()
}

/// What a request with a SAML session should get from one tenant route that
/// needs `deployments:read`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Expected {
    /// The tenant (or the session's origin tenant) is deleted.
    NotFound,
    /// The session is too old, or no longer comes through a provider the
    /// tenant (or its origin) declares.
    Expired,
    NoAccess,
    Insufficient,
    Allowed,
}

impl Expected {
    pub(crate) fn matches(self, reply: &Reply) -> bool {
        let code = reply.body.get("code").and_then(Value::as_str);
        match self {
            Self::NotFound => reply.status == 404,
            Self::Expired => reply.status == 401,
            Self::NoAccess => reply.status == 403 && code == Some("no-access"),
            Self::Insufficient => reply.status == 403 && code == Some("insufficient-permission"),
            Self::Allowed => reply.status == 200,
        }
    }
}

impl World {
    /// The server's SP metadata, parsed once.
    async fn saml_sp(&mut self, replica: usize) -> Result<SpDescriptor, Failure> {
        if let Some(sp) = &self.saml.sp {
            return Ok(sp.clone());
        }
        let index = self.replica(replica);
        let response = TestRequest::new(
            &*self.replicas[index].router,
            Method::GET,
            "/auth/sso/metadata",
        )
        .send()
        .await;
        if response.status != 200 {
            return Err(Failure::new(
                "saml-sign-in",
                format!("the SP metadata returned {}", response.status),
            ));
        }
        let sp = SpDescriptor::from_metadata_xml(response.text().as_bytes())
            .map_err(|error| Failure::new("saml-sign-in", format!("SP metadata: {error}")))?;
        self.saml.sp = Some(sp.clone());
        Ok(sp)
    }

    /// Posts a SAML response to a replica's ACS from the browser holding `binding`.
    async fn post_acs(
        &self,
        replica: usize,
        response: &str,
        relay_state: &str,
        binding: &str,
    ) -> Result<Reply, Failure> {
        let index = self.replica(replica);
        let request =
            TestRequest::new(&*self.replicas[index].router, Method::POST, "/auth/sso/acs")
                .header(
                    "cookie",
                    format!("{}={binding}", mttx_api_backend::sso::BINDING_COOKIE),
                )
                .form(&[("SAMLResponse", response), ("RelayState", relay_state)]);
        self.finish(&format!("POST /auth/sso/acs on replica {index}"), request)
            .await
    }

    /// What the IdP answers to the `AuthnRequest` at `location`, as the form
    /// the browser posts back: `(SAMLResponse, RelayState)`.
    fn idp_answer(
        &self,
        sp: &SpDescriptor,
        location: &url::Url,
        actor: Actor,
        twist: SamlTwist,
    ) -> Result<(String, String), Failure> {
        let idp_failure = |detail: String| Failure::new("saml-idp", detail);
        let decoded = decode_wire(
            location.query().unwrap_or_default().as_bytes(),
            Binding::HttpRedirect,
            WireDirection::Request,
        )
        .map_err(|error| idp_failure(format!("decoding the AuthnRequest: {error}")))?;
        let mut request = decoded.xml.clone();
        if twist == SamlTwist::Transient {
            request = String::from_utf8_lossy(&request)
                .replace(
                    NameIdFormat::EmailAddress.as_uri(),
                    NameIdFormat::Transient.as_uri(),
                )
                .into_bytes();
        }
        let generation = match twist {
            SamlTwist::ForeignKey => self.saml.generation + 1,
            _ => self.saml.generation,
        };
        let key = self.saml.key(generation).map_err(idp_failure)?;
        let now = system_time(self.now_unix());
        let parsed = key
            .idp
            .consume_authn_request(ConsumeAuthnRequest {
                sp,
                peer_crypto_policy: None,
                max_authn_request_age: None,
                saml_request: &request,
                binding: Binding::HttpRedirect,
                relay_state: decoded.relay_state.as_deref(),
                detached_signature: decoded.as_detached_signature(),
                expected_destination: IDP_SSO_URL,
                now,
                clock_skew: Duration::from_secs(100 * 365 * 24 * 3600),
            })
            .map_err(|error| idp_failure(format!("consuming the AuthnRequest: {error}")))?;
        let mut nonce = [0_u8; 8];
        self.shared.entropy.fill_bytes(&mut nonce);
        let nonce = u64::from_le_bytes(nonce);
        let name_id = match twist {
            SamlTwist::Transient => NameId::new(format!("_t{nonce:016x}"), NameIdFormat::Transient),
            _ => NameId::email(actor.email()),
        };
        let mut attributes = vec![Attribute::new("email", vec![actor.email()])];
        let groups: Vec<String> = self
            .saml
            .groups
            .get(&actor)
            .into_iter()
            .flatten()
            .map(|group| group.name().to_owned())
            .collect();
        if !groups.is_empty() {
            attributes.push(Attribute::new(GROUPS_CLAIM, groups));
        }
        let dispatch = key
            .idp
            .issue_response(IssueResponse {
                sp,
                in_response_to: &parsed,
                name_id,
                attributes,
                authn_instant: now,
                session_index: format!("sess-{nonce:016x}"),
                session_not_on_or_after: now.checked_add(Duration::from_hours(1)),
                authn_context_class_ref: AuthnContextClassRef::PasswordProtectedTransport,
                force_encrypt_assertion: Some(false),
                now,
                assertion_lifetime: Duration::from_mins(10),
                subject_confirmation_lifetime: Duration::from_mins(5),
                holder_of_key_cert: None,
            })
            .map_err(|error| idp_failure(format!("issuing the response: {error}")))?;
        let SsoResponseDispatch::Post(form) = dispatch else {
            return Err(idp_failure("the IdP answered with an artifact".to_owned()));
        };
        let relay_state = form
            .relay_state
            .ok_or_else(|| idp_failure("the IdP dropped the RelayState".to_owned()))?;
        let response = match twist {
            SamlTwist::Tampered => {
                let xml = STANDARD
                    .decode(&form.saml_response)
                    .map_err(|error| idp_failure(error.to_string()))?;
                let forged =
                    String::from_utf8_lossy(&xml).replace(&actor.email(), "intruder@example.test");
                STANDARD.encode(forged)
            }
            SamlTwist::Garbage => STANDARD.encode("<samlp:Response>not signed</samlp:Response>"),
            _ => form.saml_response,
        };
        Ok((response, relay_state))
    }

    async fn saml_sign_in(
        &mut self,
        actor: Actor,
        tenant: usize,
        replica: usize,
        twist: SamlTwist,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if twist == SamlTwist::ForeignKey && self.saml.generation >= MAX_GENERATION {
            return Ok(Outcome::Skipped);
        }
        let id = self.tenants[tenant].id.clone();
        let deleted = self.tenant_deleted(tenant).await?;
        let grant = active_grant(self, tenant);
        let start = self
            .browser(
                replica,
                Method::POST,
                "/auth/sso/start",
                &[("origin", PUBLIC_URL.to_owned())],
                Some(json!({
                    "provider": PROVIDER_ID,
                    "tenant": id,
                    "return_to": "/",
                })),
            )
            .await?;
        let fail = |property: &'static str, reply: &Reply, detail: &str| {
            Err(Failure::new(
                property,
                format!(
                    "SAML sign-in of {actor:?} to tenant {tenant} ({twist:?}) returned {} {}: {detail}",
                    reply.status, reply.body
                ),
            ))
        };
        if deleted {
            if start.status != 404 {
                return fail("saml-sign-in", &start, "the tenant is deleted");
            }
            return Ok(Outcome::Applied);
        }
        let Some(grant) = grant else {
            if start.status != 404 {
                return fail("saml-sign-in", &start, "the tenant has no SAML provider");
            }
            self.coverage.insert("saml-no-provider");
            return Ok(Outcome::Applied);
        };
        let (Some(location), Some(binding)) = (
            start
                .header("location")
                .and_then(|location| url::Url::parse(location).ok()),
            start.cookie(mttx_api_backend::sso::BINDING_COOKIE),
        ) else {
            return fail("saml-sign-in", &start, "expected a redirect to the IdP");
        };
        if start.status != 303 || !location.as_str().starts_with(IDP_SSO_URL) {
            return fail("saml-sign-in", &start, "expected a redirect to the IdP");
        }
        if self.saml.removed.contains(&actor) {
            self.coverage.insert("saml-idp-refused");
            return Ok(Outcome::Applied);
        }
        let sp = self.saml_sp(replica).await?;
        let (response, relay_state) = self.idp_answer(&sp, &location, actor, twist)?;
        let reply = self
            .post_acs(replica, &response, &relay_state, &binding)
            .await?;
        let rejected = reply.status == 401
            && reply.body.get("code").and_then(Value::as_str) == Some("saml-rejected");
        let refusal = match twist {
            SamlTwist::Transient => Some("saml-transient-refused"),
            SamlTwist::Tampered => Some("saml-tampered-refused"),
            SamlTwist::ForeignKey => Some("saml-foreign-key-refused"),
            SamlTwist::Garbage => Some("saml-malformed-refused"),
            SamlTwist::None | SamlTwist::Replay if grant.key != self.saml.generation => {
                Some("saml-rotated-refused")
            }
            SamlTwist::None | SamlTwist::Replay => None,
        };
        if let Some(label) = refusal {
            let garbage = twist == SamlTwist::Garbage && reply.status == 400;
            if !rejected && !garbage {
                return fail("saml-assertion", &reply, "the assertion must be refused");
            }
            self.coverage.insert(label);
            return Ok(Outcome::Applied);
        }
        let groups = self.saml.groups.get(&actor).cloned().unwrap_or_default();
        if granted_roles(&grant, actor, &groups).is_empty() {
            if reply.status != 403
                || reply.body.get("code").and_then(Value::as_str) != Some("not-granted")
            {
                return fail("effective-access", &reply, "no entry grants this person");
            }
            self.coverage.insert("saml-not-granted");
            return Ok(Outcome::Applied);
        }
        let Some(secret) = reply.cookie(SESSION_COOKIE).filter(|_| reply.status == 303) else {
            return fail("saml-sign-in", &reply, "the sign-in must create a session");
        };
        self.secrets.push(secret.clone());
        self.coverage.insert("saml-signed-in");
        if twist == SamlTwist::Replay {
            let again = self
                .post_acs(replica + 1, &response, &relay_state, &binding)
                .await?;
            if again.status != 400
                || again.body.get("code").and_then(Value::as_str) != Some("invalid-state")
            {
                return fail(
                    "single-use",
                    &again,
                    "a SAML assertion was accepted a second time",
                );
            }
            self.coverage.insert("saml-replay-refused");
        }
        self.saml.last = Some(Accepted {
            response,
            relay_state,
            binding,
        });
        if self.saml.sessions.len() >= MAX_SESSIONS {
            self.saml.sessions.remove(0);
        }
        self.saml.sessions.push(SamlSession {
            actor,
            secret,
            origin: tenant,
            key: self.saml.generation,
            signed_in_at: self.now_unix(),
            groups,
        });
        Ok(Outcome::Applied)
    }

    async fn saml_replay_last(&mut self, replica: usize) -> Result<Outcome, Failure> {
        let Some(last) = self.saml.last.clone() else {
            return Ok(Outcome::Skipped);
        };
        let reply = self
            .post_acs(replica, &last.response, &last.relay_state, &last.binding)
            .await?;
        if reply.status != 400 || reply.body["code"] != "invalid-state" {
            return Err(Failure::new(
                "single-use",
                format!(
                    "a SAML response replayed later returned {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        self.coverage.insert("saml-replay-refused");
        Ok(Outcome::Applied)
    }

    pub(crate) async fn act_saml(&mut self, action: &SamlAction) -> Result<Outcome, Failure> {
        match action {
            SamlAction::SignIn {
                actor,
                tenant,
                replica,
                twist,
            } => self.saml_sign_in(*actor, *tenant, *replica, *twist).await,
            SamlAction::ReplayLast { replica } => self.saml_replay_last(*replica).await,
            SamlAction::RotateKey => {
                if self.saml.generation >= MAX_GENERATION {
                    return Ok(Outcome::Skipped);
                }
                self.saml.generation += 1;
                self.coverage.insert("saml-key-rotated");
                Ok(Outcome::Applied)
            }
            SamlAction::RemoveUser { actor } => {
                self.saml.removed.insert(*actor);
                Ok(Outcome::Applied)
            }
            SamlAction::RestoreUser { actor } => {
                self.saml.removed.remove(actor);
                Ok(Outcome::Applied)
            }
            SamlAction::ToggleGroup { actor, group } => {
                let groups = self.saml.groups.entry(*actor).or_default();
                if !groups.remove(group) {
                    groups.insert(*group);
                }
                Ok(Outcome::Applied)
            }
        }
    }

    /// What `session` should get from `tenant`'s deployments, given which
    /// tenants are deleted.
    pub(crate) fn saml_expected(
        &self,
        session: &SamlSession,
        tenant: usize,
        deleted: &[bool],
    ) -> Expected {
        if deleted.get(tenant).copied().unwrap_or(true) || deleted[session.origin] {
            return Expected::NotFound;
        }
        let age = self.now_unix() - session.signed_in_at;
        let through = |tenant: usize| {
            active_grant(self, tenant)
                .filter(|grant| grant.key == session.key && age <= grant.max_age.seconds())
        };
        if through(session.origin).is_none() {
            return Expected::Expired;
        }
        let Some(grant) = through(tenant) else {
            return Expected::Expired;
        };
        let roles = granted_roles(&grant, session.actor, &session.groups);
        if roles.is_empty() {
            Expected::NoAccess
        } else if roles.contains(&Role::Administrator) {
            Expected::Allowed
        } else {
            Expected::Insufficient
        }
    }
}
