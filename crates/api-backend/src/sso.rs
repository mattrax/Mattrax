//! Sign-in with identity providers (part 02): the server's provider and each
//! tenant's, over OpenID Connect (`openidconnect`) and SAML (`saml`).
//!
//! The sign-in state is stateless: a signed envelope carries the provider, the
//! return path, the approval and the nonce. It's bound to the browser by a
//! cookie whose hash it carries, and the PKCE verifier is derived from its ID.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::Method;
use mttx_api::{SignInProtocol, SignInProvider, SignInProvidersResponse};
use mttx_config_schema::{
    OidcConfig, Provider, ServerProviderKind, Text, oidc_identity, parse_max_session_age,
};
use mttx_depot::SessionRecord;
use mttx_domain::{SecretRef, TenantId, Timestamp};
use mttx_egress::{Egress, Policy, Request};
use openidconnect::core::{CoreClient, CoreIdToken, CoreIdTokenVerifier, CoreProviderMetadata};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, RefreshToken, Scope,
};
use openidconnect::{ClaimsVerificationError, OAuth2TokenResponse as _, TokenResponse as _};
use ruse::{Errors, StatusCode};
use saml::{
    Binding, ConsumeResponse, DigestAlgorithm, Dispatch, Endpoint, IdpDescriptor, LoginTracker,
    NameIdFormat, PeerCryptoPolicy, ReplayMode, ServiceProvider, ServiceProviderConfig,
    SignatureAlgorithm, SpLogoutSigning, SpLogoutWantSigned, SpWantSigned, SsoResponseBinding,
    SsoResponseEndpoint, StartLogin,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256 as Sha256Hasher};

use crate::access::{CompiledAccess, Identity, LoginClaim, ServerSignIn, Who};
use crate::auth::{TenantContext, bad_request, internal, problem, unauthorized_code};
use crate::crypto;
use crate::oidc::{self, BearerError};
use crate::sessions::identity_from_claims;
use crate::settings::Settings;
use crate::state::ApiState;

/// How long a sign-in may take from start to callback.
pub const SIGN_IN_TTL_SECONDS: i64 = 600;
/// Name of the cookie binding a sign-in to the browser that started it.
pub const BINDING_COOKIE: &str = "__Host-mattrax_signin";
const STATE_PURPOSE: &[u8] = b"mattrax sso state v1";
const PKCE_PURPOSE: &[u8] = b"mattrax pkce v1";
const SAML_TRACKER_PURPOSE: &[u8] = b"mattrax saml login tracker v1";

/// The protocol a provider speaks, with what it needs to sign in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Protocol {
    Oidc(OidcRuntime),
    Saml(SamlRuntime),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcRuntime {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub authorization_params: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SamlRuntime {
    /// Fetched when needed. Its identity is the URL.
    MetadataUrl(String),
    /// The XML itself. Its identity includes the certificates.
    Inline(String),
}

/// A sign-in provider, ready to start or finish a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRuntime {
    /// `server` for the server's provider, or the tenant provider's `id`.
    pub id: String,
    pub name: String,
    /// The identity key.
    pub identity: String,
    pub max_session_age: u64,
    /// Fetch policy: `Trusted` for the server's own provider, `Safe` for tenants.
    pub policy: Policy,
    pub protocol: Protocol,
    /// The tenant whose start URL signs in through this provider. `None` for the server.
    pub tenant: Option<TenantId>,
    /// The OIDC settings, for refresh.
    pub oidc: Option<OidcRuntime>,
}

impl ProviderRuntime {
    pub fn sign_in_protocol(&self) -> SignInProtocol {
        match self.protocol {
            Protocol::Oidc(_) => SignInProtocol::Oidc,
            Protocol::Saml(_) => SignInProtocol::Saml,
        }
    }
}

/// The server's provider, from the environment (part 02, "Server provider").
pub fn server_runtime(
    settings: &Settings,
    now: SystemTime,
) -> Result<(ProviderRuntime, ServerSignIn), String> {
    let public_url = settings.public_url.trim_end_matches('/').to_owned();
    let max_session_age = match settings.sso_max_session_age.as_deref() {
        Some(value) => parse_max_session_age(value)
            .ok_or_else(|| format!("MATTRAX_SSO_MAX_SESSION_AGE '{value}' must look like 12h"))?,
        None => 12 * 3600,
    };
    let login_claim = settings
        .login_claim
        .as_deref()
        .map(LoginClaim::parse)
        .transpose()?;
    let cloud = settings.cloud_platform_key.is_some();
    let (kind, protocol, oidc_runtime, name) = if let Some(url) =
        settings.sso_saml_metadata_url.clone()
    {
        (
            ServerProviderKind::Saml {
                metadata_url: Some(url.clone()),
            },
            Protocol::Saml(SamlRuntime::MetadataUrl(url.clone())),
            None,
            settings
                .sso_name
                .clone()
                .unwrap_or_else(|| "SAML".to_owned()),
        )
    } else if let Some(xml) = settings.sso_saml_metadata.clone() {
        (
            ServerProviderKind::Saml { metadata_url: None },
            Protocol::Saml(SamlRuntime::Inline(xml)),
            None,
            settings
                .sso_name
                .clone()
                .unwrap_or_else(|| "SAML".to_owned()),
        )
    } else if let Some(issuer) = settings.sso_oidc_issuer.clone() {
        let client_id = settings
            .sso_oidc_client_id
            .clone()
            .ok_or_else(|| "MATTRAX_SSO_OIDC_ISSUER needs MATTRAX_SSO_OIDC_CLIENT_ID".to_owned())?;
        let authorization_params = parse_params(settings.sso_oidc_authorization_params.as_deref());
        let runtime = OidcRuntime {
            issuer: issuer.clone(),
            client_id: client_id.clone(),
            client_secret: settings.sso_oidc_client_secret.clone(),
            authorization_params,
        };
        (
            ServerProviderKind::Oidc { issuer, client_id },
            Protocol::Oidc(runtime.clone()),
            Some(runtime),
            settings
                .sso_name
                .clone()
                .unwrap_or_else(|| "Sign in".to_owned()),
        )
    } else if settings.services_url != "off" {
        let issuer = settings.services_url.clone();
        let runtime = OidcRuntime {
            issuer: issuer.clone(),
            client_id: public_url.clone(),
            client_secret: None,
            authorization_params: BTreeMap::new(),
        };
        (
            ServerProviderKind::MattraxSso {
                issuer,
                client_id: public_url.clone(),
            },
            Protocol::Oidc(runtime.clone()),
            Some(runtime),
            "Mattrax SSO".to_owned(),
        )
    } else {
        return Err(
            "MATTRAX_SERVICES_URL is off, so MATTRAX_SSO_* must name a sign-in provider".to_owned(),
        );
    };
    if login_claim.is_none() && !cloud {
        return Err(
            "MATTRAX_LOGIN_CLAIM is required unless the server runs in cloud mode".to_owned(),
        );
    }
    let identity = match &protocol {
        Protocol::Oidc(runtime) => oidc_identity(&runtime.issuer, &runtime.client_id),
        Protocol::Saml(SamlRuntime::MetadataUrl(url)) => format!("saml:{url}"),
        Protocol::Saml(SamlRuntime::Inline(xml)) => saml_inline(xml, now)?.identity,
    };
    let runtime = ProviderRuntime {
        id: "server".to_owned(),
        name,
        identity: identity.clone(),
        max_session_age,
        policy: Policy::Trusted,
        protocol,
        tenant: None,
        oidc: oidc_runtime,
    };
    let server = ServerSignIn {
        kind,
        identity,
        public_url,
        max_session_age,
        login_claim,
    };
    Ok((runtime, server))
}

fn parse_params(query: Option<&str>) -> BTreeMap<String, String> {
    query
        .map(|query| {
            url::form_urlencoded::parse(query.as_bytes())
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

/// The parsed metadata of inline SAML XML and its identity key:
/// `saml:{entity_id}#{sha256 of the sorted signing certificates}`.
pub struct InlineSaml {
    pub descriptor: IdpDescriptor,
    pub identity: String,
}

/// Parses IdP metadata, refusing aggregates and documents past their
/// `validUntil`.
fn parse_saml_metadata(xml: &[u8], now: SystemTime) -> Result<IdpDescriptor, String> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(element)) => {
                let local = element.name().local_name();
                if local.as_ref() != "EntityDescriptor" {
                    return Err("SAML metadata must be a single EntityDescriptor".to_owned());
                }
                break;
            }
            Ok(
                quick_xml::events::Event::Decl(_)
                | quick_xml::events::Event::Comment(_)
                | quick_xml::events::Event::PI(_)
                | quick_xml::events::Event::Text(_),
            ) => {}
            Ok(quick_xml::events::Event::Eof) => {
                return Err("SAML metadata has no EntityDescriptor".to_owned());
            }
            Ok(_) => return Err("SAML metadata must be a single EntityDescriptor".to_owned()),
            Err(error) => return Err(format!("SAML metadata is not valid XML: {error}")),
        }
    }
    let descriptor = IdpDescriptor::from_metadata_xml(xml).map_err(|error| error.to_string())?;
    if let Some(valid_until) = descriptor.valid_until
        && valid_until <= now
    {
        return Err("the SAML metadata is past its validUntil".to_owned());
    }
    Ok(descriptor)
}

pub fn saml_inline(xml: &str, now: SystemTime) -> Result<InlineSaml, String> {
    let descriptor = parse_saml_metadata(xml.as_bytes(), now)?;
    let mut fingerprints: Vec<[u8; 32]> = descriptor
        .signing_certs
        .iter()
        .map(|cert| cert.fingerprint_sha256())
        .collect();
    fingerprints.sort_unstable();
    let mut hasher = Sha256Hasher::new();
    for fingerprint in &fingerprints {
        hasher.update(fingerprint);
    }
    let digest = hex::encode(hasher.finalize());
    let identity = format!("saml:{}#{digest}", descriptor.entity_id);
    Ok(InlineSaml {
        descriptor,
        identity,
    })
}

/// The compiled access' provider identity for a tenant provider. Inline SAML
/// is parsed here because its identity needs its certificates.
pub fn tenant_identity(
    provider: &Provider,
    public_url: &str,
    secrets: &BTreeMap<SecretRef, String>,
    now: SystemTime,
) -> Result<String, String> {
    tenant_identity_until(provider, public_url, secrets, now).map(|(identity, _)| identity)
}

/// A tenant provider's identity, and the `validUntil` of its inline SAML
/// metadata, after which the identity no longer compiles.
pub fn tenant_identity_until(
    provider: &Provider,
    public_url: &str,
    secrets: &BTreeMap<SecretRef, String>,
    now: SystemTime,
) -> Result<(String, Option<SystemTime>), String> {
    if let Some(saml) = &provider.saml {
        if let Some(url) = &saml.metadata_url {
            return Ok((format!("saml:{}", resolve_text(url, secrets)?), None));
        }
        let xml = resolve_opt(&saml.metadata, secrets)?
            .ok_or_else(|| "the SAML provider needs metadata or metadata_url".to_owned())?;
        let inline = saml_inline(&xml, now)?;
        return Ok((inline.identity, inline.descriptor.valid_until));
    }
    provider
        .identity_key(Some(public_url))
        .map(|identity| (identity, None))
        .ok_or_else(|| "the provider's settings are incomplete".to_owned())
}

fn resolve_text(text: &Text, secrets: &BTreeMap<SecretRef, String>) -> Result<String, String> {
    match text {
        Text::Plain(value) => Ok(value.clone()),
        Text::Secret { name, version } => {
            let reference = SecretRef {
                name: name.clone(),
                version: *version,
            };
            secrets
                .get(&reference)
                .cloned()
                .ok_or_else(|| format!("SSO secret '{reference}' is missing"))
        }
    }
}

fn resolve_opt(
    text: &Option<Text>,
    secrets: &BTreeMap<SecretRef, String>,
) -> Result<Option<String>, String> {
    text.as_ref()
        .map(|text| resolve_text(text, secrets))
        .transpose()
}

/// The runtime for one of a tenant's sign-in providers (token providers excluded).
pub fn tenant_runtime(
    provider: &Provider,
    context: &TenantContext,
    public_url: &str,
    max_session_age: u64,
    now: SystemTime,
) -> Result<Option<ProviderRuntime>, String> {
    let empty = BTreeMap::new();
    let secrets = context
        .config
        .as_ref()
        .map(|config| &config.secrets)
        .unwrap_or(&empty);
    if provider.is_token_provider() {
        return Ok(None);
    }
    let identity = tenant_identity(provider, public_url, secrets, now)?;
    let protocol = if let Some(saml) = &provider.saml {
        let runtime = match (&saml.metadata_url, &saml.metadata) {
            (Some(url), None) => SamlRuntime::MetadataUrl(resolve_text(url, secrets)?),
            (None, Some(_)) => {
                SamlRuntime::Inline(resolve_opt(&saml.metadata, secrets)?.unwrap_or_default())
            }
            _ => return Err("SAML needs exactly one of metadata and metadata_url".to_owned()),
        };
        Protocol::Saml(runtime)
    } else if let Some(oidc_config) = &provider.oidc {
        Protocol::Oidc(oidc_runtime(oidc_config, secrets)?)
    } else {
        return Err("the provider has neither saml nor oidc".to_owned());
    };
    let oidc = match &protocol {
        Protocol::Oidc(runtime) => Some(runtime.clone()),
        Protocol::Saml(_) => None,
    };
    let max_session_age = provider
        .max_session_age
        .as_deref()
        .and_then(parse_max_session_age)
        .unwrap_or(max_session_age);
    Ok(Some(ProviderRuntime {
        id: provider.id.clone(),
        name: resolve_opt(&provider.name, secrets)?.unwrap_or_else(|| provider.id.clone()),
        identity,
        max_session_age,
        policy: Policy::Safe,
        protocol,
        tenant: context.tenant.id.clone().into(),
        oidc,
    }))
}

fn oidc_runtime(
    config: &OidcConfig,
    secrets: &BTreeMap<SecretRef, String>,
) -> Result<OidcRuntime, String> {
    let client_id = config
        .client_id
        .as_ref()
        .map(|text| resolve_text(text, secrets))
        .transpose()?
        .ok_or_else(|| "a sign-in provider needs client_id".to_owned())?;
    Ok(OidcRuntime {
        issuer: resolve_text(&config.issuer, secrets)?,
        client_id,
        client_secret: resolve_opt(&config.client_secret, secrets)?,
        authorization_params: config.authorization_params.clone().into_iter().collect(),
    })
}

/// A tenant's sign-in provider by `id`.
pub fn tenant_provider(
    state: &ApiState,
    context: &TenantContext,
    id: &str,
) -> Result<Option<ProviderRuntime>, Errors<()>> {
    let Some(config) = &context.config else {
        return Ok(None);
    };
    let Some(provider) = config
        .config
        .tenant
        .providers
        .iter()
        .find(|provider| provider.id == id)
    else {
        return Ok(None);
    };
    let max = state.server_provider.max_session_age;
    tenant_runtime(
        provider,
        context,
        &state.settings.public_url,
        max,
        system_time(state.now()),
    )
    .map_err(internal)
}

/// The token providers of a tenant whose issuer matches, as `(audience, identity)`.
pub fn token_providers(
    state: &ApiState,
    context: &TenantContext,
    issuer: &str,
) -> Result<Vec<(String, String)>, Errors<()>> {
    let Some(config) = &context.config else {
        return Ok(Vec::new());
    };
    let public = state.settings.public_url.trim_end_matches('/');
    let mut found = Vec::new();
    for provider in &config.config.tenant.providers {
        if !provider.is_token_provider() {
            continue;
        }
        let Some(oidc) = &provider.oidc else { continue };
        let provider_issuer = oidc.issuer.as_plain().unwrap_or_default();
        if provider_issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
            continue;
        }
        let audience = match &oidc.audience {
            Some(text) => resolve_text(text, &config.secrets).map_err(internal)?,
            None => public.to_owned(),
        };
        found.push((
            audience.clone(),
            mttx_config_schema::oidc_token_identity(provider_issuer, &audience),
        ));
    }
    Ok(found)
}

/// The sign-in options for the server (`tenant` is `None`) or one tenant.
pub fn sign_in_providers(
    state: &ApiState,
    tenant: Option<&TenantContext>,
) -> Result<SignInProvidersResponse, Errors<()>> {
    let mut providers = Vec::new();
    match tenant {
        None => providers.push(state.server_provider_option()),
        Some(context) => {
            if let Some(config) = &context.config {
                for provider in &config.config.tenant.providers {
                    if let Some(runtime) = tenant_runtime(
                        provider,
                        context,
                        &state.settings.public_url,
                        state.server_provider.max_session_age,
                        system_time(state.now()),
                    )
                    .map_err(internal)?
                    {
                        providers.push(SignInProvider {
                            id: runtime.id.clone(),
                            name: runtime.name.clone(),
                            protocol: runtime.sign_in_protocol(),
                        });
                    }
                }
            }
            if context.access.uses_server() {
                providers.push(state.server_provider_option());
            }
        }
    }
    Ok(SignInProvidersResponse { providers })
}

impl ApiState {
    fn server_provider_option(&self) -> SignInProvider {
        SignInProvider {
            id: "server".to_owned(),
            name: self.server_provider.name.clone(),
            protocol: self.server_provider.sign_in_protocol(),
        }
    }
}

/// The signed sign-in state (part 02, "Supporting routes").
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignInState {
    pub id: String,
    /// `server` or `<tenant>/<provider>`.
    pub provider: String,
    /// The tenant whose start URL began the sign-in, if any.
    pub tenant: Option<String>,
    pub return_to: String,
    pub approval: Option<String>,
    pub nonce: String,
    /// SHA-256 (hex) of the binding cookie's secret.
    pub binding: String,
    /// Unix seconds when the sign-in started.
    pub started_at: i64,
    /// The SAML login tracker, sealed with the server key.
    pub saml_tracker: Option<String>,
}

/// A successful sign-in, before a session is created.
pub struct SignedIn {
    pub identity: Identity,
    pub provider: ProviderRuntime,
    pub tenant: Option<TenantId>,
    pub approval: Option<String>,
    pub return_to: String,
    pub idp_refresh_token: Option<String>,
    /// The binding cookie's hash, compared against the browser that started the sign-in.
    pub binding: String,
}

/// Starts a sign-in: builds the signed state and returns where to send the browser.
pub struct Started {
    pub redirect: Dispatch,
    pub binding_secret: String,
}

/// Returns a same-origin path, or `/`.
pub fn safe_return(value: &str) -> Result<String, Errors<()>> {
    if value.starts_with('/') && !value.starts_with("//") && !value.contains('\\') {
        Ok(value.to_owned())
    } else {
        Err(bad_request(
            "invalid-return-to",
            "return_to must be a path on this server",
        ))
    }
}

pub fn callback_url(state: &ApiState) -> String {
    format!(
        "{}/auth/sso/callback",
        state.base_url().trim_end_matches('/')
    )
}

pub fn acs_url(state: &ApiState) -> String {
    format!("{}/auth/sso/acs", state.base_url().trim_end_matches('/'))
}

pub fn metadata_url(state: &ApiState) -> String {
    format!(
        "{}/auth/sso/metadata",
        state.base_url().trim_end_matches('/')
    )
}

fn sign_state(state: &ApiState, value: &SignInState) -> Result<String, Errors<()>> {
    state
        .crypto
        .sign_envelope(STATE_PURPOSE, value)
        .map_err(internal)
}

fn open_state(state: &ApiState, token: &str) -> Result<SignInState, Errors<()>> {
    let value: SignInState = state
        .crypto
        .verify_envelope(STATE_PURPOSE, token)
        .ok_or_else(|| bad_request("invalid-state", "the sign-in state is invalid"))?;
    let age = state.now().unix_timestamp() - value.started_at;
    if !(0..=SIGN_IN_TTL_SECONDS).contains(&age) {
        return Err(unauthorized_code(
            "sign-in-expired",
            "the sign-in took too long; start again",
        ));
    }
    Ok(value)
}

fn pkce_verifier(state: &ApiState, id: &str) -> String {
    URL_SAFE_NO_PAD.encode(state.crypto.hmac(PKCE_PURPOSE, id.as_bytes()))
}

fn random_text(state: &ApiState, bytes: usize) -> String {
    let mut out = vec![0_u8; bytes];
    state.entropy.fill_bytes(&mut out);
    URL_SAFE_NO_PAD.encode(out)
}

/// Builds the sign-in redirect for `provider`.
pub async fn start(
    state: &ApiState,
    provider: &ProviderRuntime,
    tenant: Option<&TenantId>,
    return_to: &str,
    approval: Option<String>,
) -> Result<Started, Errors<()>> {
    let return_to = safe_return(return_to)?;
    let id = random_text(state, 24);
    let nonce = random_text(state, 16);
    let binding_secret = crypto::generate_secret(&*state.entropy);
    let mut sign_in = SignInState {
        id: id.clone(),
        provider: if provider.tenant.is_some() {
            format!(
                "{}/{}",
                provider
                    .tenant
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                provider.id
            )
        } else {
            "server".to_owned()
        },
        tenant: tenant.map(ToString::to_string),
        return_to,
        approval,
        nonce: nonce.clone(),
        binding: hex::encode(crypto::hash_secret(&binding_secret)),
        started_at: state.now().unix_timestamp(),
        saml_tracker: None,
    };
    let redirect = match &provider.protocol {
        Protocol::Oidc(runtime) => {
            let metadata = oidc_metadata(state, provider, runtime)
                .await
                .map_err(|error| {
                    problem(StatusCode::BAD_GATEWAY, "idp-unavailable", describe(error))
                })?;
            let token_uri = oidc::token_endpoint(&metadata).map_err(internal)?;
            let auth_type = oidc::auth_type(
                &oidc::auth_methods(&metadata),
                runtime.client_secret.is_some(),
            );
            let redirect = RedirectUrl::new(callback_url(state))
                .map_err(|error| internal(error.to_string()))?;
            let client = CoreClient::from_provider_metadata(
                metadata,
                ClientId::new(runtime.client_id.clone()),
                runtime.client_secret.clone().map(ClientSecret::new),
            )
            .set_auth_type(auth_type)
            .set_redirect_uri(redirect)
            .set_token_uri(token_uri);
            let verifier = pkce_verifier(state, &id);
            let mut request = client
                .authorize_url(
                    openidconnect::core::CoreAuthenticationFlow::AuthorizationCode,
                    {
                        let id = id.clone();
                        move || CsrfToken::new(id.clone())
                    },
                    {
                        let nonce = nonce.clone();
                        move || Nonce::new(nonce.clone())
                    },
                )
                .add_scope(Scope::new("email".to_owned()))
                .add_scope(Scope::new("profile".to_owned()))
                .add_scope(Scope::new("offline_access".to_owned()))
                .set_pkce_challenge(PkceCodeChallenge::from_code_verifier_sha256(
                    &PkceCodeVerifier::new(verifier),
                ));
            for (key, value) in &runtime.authorization_params {
                request = request.add_extra_param(key.clone(), value.clone());
            }
            let (url, _, _) = request.url();
            Dispatch::Redirect(url)
        }
        Protocol::Saml(runtime) => {
            let idp = saml_descriptor(state, provider.policy, runtime).await?;
            let sp = service_provider(state)?;
            let result = sp
                .start_login(
                    &idp,
                    StartLogin {
                        relay_state: None,
                        binding: Binding::HttpRedirect,
                        force_authn: false,
                        is_passive: false,
                        requested_name_id_format: Some(NameIdFormat::EmailAddress),
                        requested_authn_context: None,
                        acs_index: None,
                        acs_url: None,
                        response_binding: None,
                    },
                )
                .map_err(|error| internal(error.to_string()))?;
            let mut tracker = result.tracker.to_payload();
            tracker.issued_at = system_time(state.now());
            sign_in.saml_tracker = Some(
                tracker
                    .seal(&saml_tracker_key(state))
                    .map_err(|error| internal(error.to_string()))?,
            );
            result.dispatch
        }
    };
    let signed = sign_state(state, &sign_in)?;
    let dispatch = match redirect {
        Dispatch::Redirect(mut url) => {
            if matches!(provider.protocol, Protocol::Saml(_)) {
                url.query_pairs_mut().append_pair("RelayState", &signed);
            } else {
                let others: Vec<(String, String)> = url
                    .query_pairs()
                    .filter(|(key, _)| key != "state")
                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                    .collect();
                url.query_pairs_mut()
                    .clear()
                    .extend_pairs(others)
                    .append_pair("state", &signed);
            }
            Dispatch::Redirect(url)
        }
        Dispatch::Post(mut form) => {
            form.relay_state = Some(signed);
            Dispatch::Post(form)
        }
    };
    Ok(Started {
        redirect: dispatch,
        binding_secret,
    })
}

fn saml_tracker_key(state: &ApiState) -> [u8; 32] {
    state
        .crypto
        .hmac(SAML_TRACKER_PURPOSE, b"login tracker key")
}

/// How long fetched SAML metadata is reused.
pub const SAML_METADATA_TTL_SECONDS: i64 = 600;

/// Why SAML metadata couldn't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetadataError {
    /// The metadata URL couldn't be reached, or answered with an error.
    Unreachable(String),
    /// The document isn't a single, current `EntityDescriptor`.
    Invalid(String),
}

impl MetadataError {
    fn into_problem(self) -> Errors<()> {
        match self {
            Self::Unreachable(message) => {
                problem(StatusCode::BAD_GATEWAY, "idp-unavailable", message)
            }
            Self::Invalid(message) => bad_request("invalid-provider", message),
        }
    }
}

#[derive(Clone, Debug)]
struct SamlDocument {
    body: bytes::Bytes,
    fetched_at: Timestamp,
}

/// SAML metadata fetched from `metadata_url`s, per URL and fetch policy, so
/// a tenant naming the server's URL can't reuse its trusted fetch.
///
/// Only documents that parsed are kept, and every use parses the copy again,
/// so the single-`EntityDescriptor` rule and `validUntil` still hold.
/// Failures aren't kept.
#[derive(Debug, Default)]
pub struct SamlMetadataCache {
    entries: tokio::sync::RwLock<BTreeMap<(String, bool), SamlDocument>>,
}

impl SamlMetadataCache {
    /// The IdP descriptor at `url`. Without `refetch`, a copy younger than
    /// `SAML_METADATA_TTL_SECONDS` is reused. With `refetch` (an assertion
    /// no cached certificate verified), the URL is fetched again unless the
    /// copy is younger than `oidc::REFETCH_SECONDS`, which gives `None`.
    pub async fn descriptor(
        &self,
        egress: &dyn Egress,
        now: Timestamp,
        policy: Policy,
        url: &str,
        refetch: bool,
    ) -> Result<Option<IdpDescriptor>, MetadataError> {
        let key = (url.to_owned(), policy == Policy::Trusted);
        let cached = self.entries.read().await.get(&key).cloned();
        if let Some(found) = cached {
            let age = now.unix_timestamp() - found.fetched_at.unix_timestamp();
            let limit = if refetch {
                oidc::REFETCH_SECONDS
            } else {
                SAML_METADATA_TTL_SECONDS
            };
            if (0..limit).contains(&age) {
                if refetch {
                    return Ok(None);
                }
                return parse_saml_metadata(&found.body, system_time(now))
                    .map(Some)
                    .map_err(MetadataError::Invalid);
            }
        }
        let parsed =
            url::Url::parse(url).map_err(|error| MetadataError::Invalid(error.to_string()))?;
        let response = egress
            .send(policy, Request::new(Method::GET, parsed))
            .await
            .map_err(|error| MetadataError::Unreachable(error.to_string()))?;
        if !response.status.is_success() {
            return Err(MetadataError::Unreachable(
                "the SAML metadata endpoint returned an error".to_owned(),
            ));
        }
        let descriptor = parse_saml_metadata(&response.body, system_time(now))
            .map_err(MetadataError::Invalid)?;
        self.entries.write().await.insert(
            key,
            SamlDocument {
                body: response.body,
                fetched_at: now,
            },
        );
        Ok(Some(descriptor))
    }
}

/// The IdP's descriptor: parsed from inline metadata, or from the cached
/// `metadata_url` document.
async fn saml_descriptor(
    state: &ApiState,
    policy: Policy,
    runtime: &SamlRuntime,
) -> Result<IdpDescriptor, Errors<()>> {
    match runtime {
        SamlRuntime::Inline(xml) => saml_inline(xml, system_time(state.now()))
            .map(|inline| inline.descriptor)
            .map_err(|message| bad_request("invalid-provider", message)),
        SamlRuntime::MetadataUrl(url) => state
            .saml_metadata
            .descriptor(&*state.egress, state.now(), policy, url, false)
            .await
            .map_err(MetadataError::into_problem)?
            .ok_or_else(|| internal("the SAML metadata cache returned nothing")),
    }
}

/// A newly fetched descriptor for `metadata_url` providers, when a refetch is
/// due. Inline metadata only changes with a deployment, so it gives `None`.
async fn refetched_saml_descriptor(
    state: &ApiState,
    policy: Policy,
    runtime: &SamlRuntime,
) -> Result<Option<IdpDescriptor>, Errors<()>> {
    match runtime {
        SamlRuntime::Inline(_) => Ok(None),
        SamlRuntime::MetadataUrl(url) => state
            .saml_metadata
            .descriptor(&*state.egress, state.now(), policy, url, true)
            .await
            .map_err(MetadataError::into_problem),
    }
}

fn service_provider(state: &ApiState) -> Result<ServiceProvider, Errors<()>> {
    let acs = acs_url(state);
    ServiceProvider::new(ServiceProviderConfig {
        entity_id: metadata_url(state),
        acs: vec![SsoResponseEndpoint::post(acs, 0, true)],
        slo: Vec::<Endpoint>::new(),
        name_id_formats: vec![NameIdFormat::EmailAddress],
        signing_key: None,
        decryption_key: None,
        sign_authn_requests: false,
        want_signed: SpWantSigned {
            response: false,
            assertions: true,
        },
        allow_unsolicited: false,
        logout_signing: SpLogoutSigning {
            sign_requests: false,
            sign_responses: false,
        },
        logout_want_signed: SpLogoutWantSigned {
            requests: false,
            responses: false,
        },
        default_peer_crypto_policy: PeerCryptoPolicy::strong_defaults(),
        verifier: None,
        outbound_signature_algorithm: SignatureAlgorithm::RsaSha256,
        outbound_digest_algorithm: DigestAlgorithm::Sha256,
    })
    .map_err(|error| internal(error.to_string()))
}

/// The SAML service provider metadata for this server.
pub fn sp_metadata(state: &ApiState) -> Result<String, Errors<()>> {
    service_provider(state)?
        .metadata_xml(false)
        .map_err(|error| internal(error.to_string()))
}

/// The SAML assertion consumer. `relay_state` is the signed state; `saml_response` is base64.
pub async fn acs(
    state: &ApiState,
    relay_state: &str,
    saml_response: &str,
    binding_cookie: Option<&str>,
) -> Result<SignedIn, Errors<()>> {
    let sign_in = open_state(state, relay_state)?;
    verify_binding(&sign_in, binding_cookie)?;
    let (provider, tenant) = resolve_sign_in(state, &sign_in).await?;
    let Protocol::Saml(runtime) = &provider.protocol else {
        return Err(bad_request(
            "invalid-provider",
            "this provider doesn't use SAML",
        ));
    };
    let tracker_blob = sign_in
        .saml_tracker
        .as_deref()
        .ok_or_else(|| bad_request("invalid-state", "the SAML login tracker is missing"))?;
    let tracker = LoginTracker::open(
        tracker_blob,
        &saml_tracker_key(state),
        system_time(state.now()),
        Duration::from_secs(SIGN_IN_TTL_SECONDS as u64),
    )
    .map_err(|error| {
        bad_request(
            "invalid-state",
            format!("invalid SAML login tracker: {error}"),
        )
    })?;
    let idp = saml_descriptor(state, provider.policy, runtime).await?;
    let sp = service_provider(state)?;
    let response_xml = base64::engine::general_purpose::STANDARD
        .decode(saml_response)
        .or_else(|_| URL_SAFE_NO_PAD.decode(saml_response))
        .map_err(|_| bad_request("invalid-response", "the SAML response isn't base64"))?;
    let consume = |idp: &IdpDescriptor| {
        sp.consume_response(ConsumeResponse {
            idp,
            peer_crypto_policy: None,
            saml_response: &response_xml,
            binding: SsoResponseBinding::HttpPost,
            relay_state: Some(relay_state),
            tracker: Some(&tracker),
            expected_destination: &acs_url(state),
            now: system_time(state.now()),
            clock_skew: Duration::from_secs(60),
            replay_cache: None,
            replay_mode: ReplayMode::All,
            holder_of_key_cert: None,
        })
    };
    let assertion = match consume(&idp) {
        Ok(assertion) => assertion,
        Err(error) => match refetched_saml_descriptor(state, provider.policy, runtime).await? {
            Some(refetched) => consume(&refetched)
                .map_err(|error| unauthorized_code("saml-rejected", error.to_string()))?,
            None => return Err(unauthorized_code("saml-rejected", error.to_string())),
        },
    };
    if matches!(assertion.name_id().format, NameIdFormat::Transient) {
        return Err(unauthorized_code(
            "saml-rejected",
            "transient NameIDs aren't accepted",
        ));
    }
    let replay_key = hex::encode(Sha256Hasher::digest(assertion.assertion_id().as_bytes()));
    let expires_at = assertion
        .not_on_or_after()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .and_then(|seconds| Timestamp::from_unix_timestamp(seconds).ok())
        .unwrap_or_else(|| state.now().add_seconds(3600));
    let first = state
        .depot
        .ephemeral_insert(
            "saml-assertion",
            &format!("{}:{replay_key}", provider.identity),
            &[],
            expires_at.add_seconds(60),
            state.now(),
        )
        .await
        .map_err(internal)?;
    if !first {
        return Err(unauthorized_code(
            "saml-rejected",
            "this SAML assertion was already used",
        ));
    }
    let email = saml_email(&assertion);
    let mut claims = serde_json::Map::new();
    for attribute in assertion.attributes() {
        let values: Vec<Value> = attribute
            .values
            .iter()
            .cloned()
            .map(Value::String)
            .collect();
        let value = if values.len() == 1 {
            values[0].clone()
        } else {
            Value::Array(values)
        };
        claims.insert(attribute.name.clone(), value);
    }
    if let Some(email) = &email {
        claims.insert("email".to_owned(), Value::String(email.clone()));
        claims.insert("email_verified".to_owned(), Value::Bool(true));
    }
    let subject = assertion.name_id().value.clone();
    let identity =
        identity_from_claims(&provider.identity, &subject, &Value::Object(claims), false);
    Ok(SignedIn {
        identity,
        provider,
        tenant,
        approval: sign_in.approval,
        return_to: sign_in.return_to,
        idp_refresh_token: None,
        binding: sign_in.binding,
    })
}

fn saml_email(assertion: &saml::Identity) -> Option<String> {
    let from_attribute = assertion
        .attributes()
        .iter()
        .find(|attribute| {
            attribute.name == "email"
                || attribute.name
                    == "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress"
        })
        .and_then(|attribute| attribute.values.first().cloned());
    from_attribute.or_else(|| {
        let name_id = assertion.name_id();
        let is_email = matches!(name_id.format, NameIdFormat::EmailAddress);
        (is_email && name_id.value.contains('@')).then(|| name_id.value.clone())
    })
}

pub(crate) fn timestamp(time: SystemTime) -> Option<Timestamp> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Timestamp::from_unix_timestamp(i64::try_from(seconds).ok()?).ok()
}

pub(crate) fn system_time(timestamp: Timestamp) -> SystemTime {
    let seconds = timestamp.unix_timestamp().max(0) as u64;
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn verify_binding(sign_in: &SignInState, cookie: Option<&str>) -> Result<(), Errors<()>> {
    let secret = cookie.ok_or_else(|| {
        unauthorized_code(
            "sign-in-binding",
            "this sign-in must finish in the browser that started it",
        )
    })?;
    if hex::encode(crypto::hash_secret(secret)) == sign_in.binding {
        Ok(())
    } else {
        Err(unauthorized_code(
            "sign-in-binding",
            "this sign-in must finish in the browser that started it",
        ))
    }
}

/// The provider a signed state names, and its tenant.
async fn resolve_sign_in(
    state: &ApiState,
    sign_in: &SignInState,
) -> Result<(ProviderRuntime, Option<TenantId>), Errors<()>> {
    if sign_in.provider == "server" {
        return Ok((state.server_provider.clone(), None));
    }
    let (tenant_raw, provider_id) = sign_in
        .provider
        .split_once('/')
        .ok_or_else(|| bad_request("invalid-state", "the sign-in state names no provider"))?;
    let tenant = TenantId::parse(tenant_raw)
        .map_err(|_| bad_request("invalid-state", "the sign-in state names no tenant"))?;
    let context = state.tenant_context(&tenant, false).await?;
    let provider = tenant_provider(state, &context, provider_id)?.ok_or_else(|| {
        unauthorized_code("provider-removed", "this sign-in provider was removed")
    })?;
    Ok((provider, Some(tenant)))
}

/// The OIDC redirect URI: exchanges the code, verifies the ID token and reads
/// its claims.
pub async fn callback(
    state: &ApiState,
    code: &str,
    state_param: &str,
    binding_cookie: Option<&str>,
) -> Result<SignedIn, Errors<()>> {
    let sign_in = open_state(state, state_param)?;
    verify_binding(&sign_in, binding_cookie)?;
    let (provider, tenant) = resolve_sign_in(state, &sign_in).await?;
    let Protocol::Oidc(runtime) = &provider.protocol else {
        return Err(bad_request(
            "invalid-provider",
            "this provider doesn't use OpenID Connect",
        ));
    };
    let metadata = oidc_metadata(state, &provider, runtime)
        .await
        .map_err(|error| problem(StatusCode::BAD_GATEWAY, "idp-unavailable", describe(error)))?;
    let token_uri = oidc::token_endpoint(&metadata).map_err(internal)?;
    let auth_type = oidc::auth_type(
        &oidc::auth_methods(&metadata),
        runtime.client_secret.is_some(),
    );
    let redirect =
        RedirectUrl::new(callback_url(state)).map_err(|error| internal(error.to_string()))?;
    let client = CoreClient::from_provider_metadata(
        metadata.clone(),
        ClientId::new(runtime.client_id.clone()),
        runtime.client_secret.clone().map(ClientSecret::new),
    )
    .set_auth_type(auth_type)
    .set_redirect_uri(redirect)
    .set_token_uri(token_uri);
    let verifier = pkce_verifier(state, &sign_in.id);
    let http = oidc::SafeHttp {
        egress: Arc::clone(&state.egress),
        policy: provider.policy,
    };
    let exchange = client
        .exchange_code(AuthorizationCode::new(code.to_owned()))
        .set_pkce_verifier(PkceCodeVerifier::new(verifier))
        .request_async(&http)
        .await
        .map_err(|error| unauthorized_code("idp-rejected", error.to_string()))?;
    let id_token = exchange.id_token().ok_or_else(|| {
        unauthorized_code("idp-rejected", "the identity provider sent no ID token")
    })?;
    verify_id_token(
        state,
        &provider,
        runtime,
        metadata,
        id_token,
        Some(&sign_in.nonce),
    )
    .await
    .map_err(|error| match error {
        TokenCheck::Invalid(message) => unauthorized_code("idp-rejected", message),
        TokenCheck::Unreachable(message) => {
            problem(StatusCode::BAD_GATEWAY, "idp-unavailable", message)
        }
    })?;
    let claims = jwt_payload(&id_token.to_string())
        .ok_or_else(|| unauthorized_code("idp-rejected", "the ID token payload is malformed"))?;
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .ok_or_else(|| unauthorized_code("idp-rejected", "the ID token has no subject"))?
        .to_owned();
    let identity = identity_from_claims(&provider.identity, &subject, &claims, false);
    let refresh = exchange.refresh_token().map(|token| token.secret().clone());
    Ok(SignedIn {
        identity,
        provider,
        tenant,
        approval: sign_in.approval,
        return_to: sign_in.return_to,
        idp_refresh_token: refresh,
        binding: sign_in.binding,
    })
}

/// The claims in a JWT's payload. Only used after the signature has verified.
pub fn jwt_payload(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The provider's discovery document and keys, from the per-issuer cache.
async fn oidc_metadata(
    state: &ApiState,
    provider: &ProviderRuntime,
    runtime: &OidcRuntime,
) -> Result<CoreProviderMetadata, BearerError> {
    oidc::provider_metadata(
        &state.issuers,
        &*state.egress,
        state.now(),
        provider.policy,
        &runtime.issuer,
    )
    .await
}

fn describe(error: BearerError) -> String {
    match error {
        BearerError::Unreachable(message) => message,
        BearerError::Malformed | BearerError::NoKey | BearerError::Invalid => {
            "the identity provider's discovery document is invalid".to_owned()
        }
    }
}

fn id_token_verifier(
    state: &ApiState,
    metadata: CoreProviderMetadata,
    runtime: &OidcRuntime,
) -> CoreIdTokenVerifier<'static> {
    let client_id = ClientId::new(runtime.client_id.clone());
    let issuer = metadata.issuer().clone();
    let algs = metadata.id_token_signing_alg_values_supported().clone();
    let keys = metadata.jwks().clone();
    let verifier = match &runtime.client_secret {
        Some(secret) => CoreIdTokenVerifier::new_confidential_client(
            client_id,
            ClientSecret::new(secret.clone()),
            issuer,
            keys,
        ),
        None => CoreIdTokenVerifier::new_public_client(client_id, issuer, keys),
    };
    let clock = Arc::clone(&state.clock);
    verifier.set_allowed_algs(algs).set_time_fn(move || {
        chrono::DateTime::from_timestamp(clock.now().unix_timestamp(), 0)
            .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC)
    })
}

/// Why an ID token didn't verify.
enum TokenCheck {
    Invalid(String),
    Unreachable(String),
}

/// Verifies an ID token with the provider's cached keys. A signature no
/// cached key verifies refetches the keys once (at most once a minute), so
/// the provider can rotate them. `nonce` is checked when given.
async fn verify_id_token(
    state: &ApiState,
    provider: &ProviderRuntime,
    runtime: &OidcRuntime,
    metadata: CoreProviderMetadata,
    id_token: &CoreIdToken,
    nonce: Option<&str>,
) -> Result<(), TokenCheck> {
    let check = move |received: Option<&Nonce>| match nonce {
        None => Ok(()),
        Some(expected) if received.map(|value| value.secret().as_str()) == Some(expected) => Ok(()),
        Some(_) => Err("the ID token's nonce doesn't match".to_owned()),
    };
    let error = match id_token.claims(&id_token_verifier(state, metadata, runtime), check) {
        Ok(_) => return Ok(()),
        Err(error) => error,
    };
    if !matches!(error, ClaimsVerificationError::SignatureVerification(_)) {
        return Err(TokenCheck::Invalid(error.to_string()));
    }
    let rotated = oidc::rotated_metadata(
        &state.issuers,
        &*state.egress,
        state.now(),
        provider.policy,
        &runtime.issuer,
    )
    .await
    .map_err(|failure| match failure {
        BearerError::Unreachable(message) => TokenCheck::Unreachable(message),
        _ => TokenCheck::Invalid(error.to_string()),
    })?
    .ok_or_else(|| TokenCheck::Invalid(error.to_string()))?;
    id_token
        .claims(&id_token_verifier(state, rotated, runtime), check)
        .map(|_| ())
        .map_err(|error| TokenCheck::Invalid(error.to_string()))
}

/// Reads the provider's UserInfo endpoint with a refreshed access token. Its
/// `sub` must equal the session's subject. A refusal or a mismatch ends the
/// session; a server error or an unreachable endpoint doesn't.
async fn user_info(
    state: &ApiState,
    policy: Policy,
    url: url::Url,
    access_token: &str,
    subject: &str,
) -> Result<Value, RefreshError> {
    let mut request = Request::new(Method::GET, url);
    let bearer = http::HeaderValue::from_str(&format!("Bearer {access_token}"))
        .map_err(|_| RefreshError::Refused)?;
    request.headers.insert(http::header::AUTHORIZATION, bearer);
    request.headers.insert(
        http::header::ACCEPT,
        http::HeaderValue::from_static("application/json"),
    );
    let response = state
        .egress
        .send(policy, request)
        .await
        .map_err(|error| RefreshError::Unreachable(error.to_string()))?;
    if response.status.is_server_error() {
        return Err(RefreshError::Unreachable(format!(
            "the UserInfo endpoint answered {}",
            response.status
        )));
    }
    if !response.status.is_success() {
        return Err(RefreshError::Refused);
    }
    let claims: Value =
        serde_json::from_slice(&response.body).map_err(|_| RefreshError::Refused)?;
    if !claims.is_object() || claims.get("sub").and_then(Value::as_str) != Some(subject) {
        return Err(RefreshError::Refused);
    }
    Ok(claims)
}

/// What a refresh returns.
pub struct RefreshOutcome {
    pub claims: Value,
    pub refresh_token: Option<String>,
}

#[derive(Debug)]
pub enum RefreshError {
    /// The IdP refused the refresh token, or the claims don't match the session.
    Refused,
    /// The IdP couldn't be reached.
    Unreachable(String),
}

/// Refreshes a session's claims with its IdP (part 02, "How long a session lasts").
pub async fn refresh_claims(
    state: &ApiState,
    provider: &ProviderRuntime,
    record: &SessionRecord,
    token: &str,
) -> Result<RefreshOutcome, RefreshError> {
    let Some(runtime) = &provider.oidc else {
        return Err(RefreshError::Refused);
    };
    let metadata = oidc_metadata(state, provider, runtime)
        .await
        .map_err(|error| RefreshError::Unreachable(describe(error)))?;
    let user_info_url = metadata.userinfo_endpoint().map(|url| url.url().clone());
    let token_uri = oidc::token_endpoint(&metadata).map_err(|_| RefreshError::Refused)?;
    let auth_type = oidc::auth_type(
        &oidc::auth_methods(&metadata),
        runtime.client_secret.is_some(),
    );
    let redirect = RedirectUrl::new(callback_url(state)).map_err(|_| RefreshError::Refused)?;
    let client = CoreClient::from_provider_metadata(
        metadata.clone(),
        ClientId::new(runtime.client_id.clone()),
        runtime.client_secret.clone().map(ClientSecret::new),
    )
    .set_auth_type(auth_type)
    .set_redirect_uri(redirect)
    .set_token_uri(token_uri);
    let http = oidc::SafeHttp {
        egress: Arc::clone(&state.egress),
        policy: provider.policy,
    };
    let refresh = RefreshToken::new(token.to_owned());
    let mut retried = false;
    let response = loop {
        match client
            .exchange_refresh_token(&refresh)
            .request_async(&http)
            .await
        {
            Ok(response) => break response,
            Err(openidconnect::RequestTokenError::Request(_)) if !retried => retried = true,
            Err(error @ openidconnect::RequestTokenError::Request(_)) => {
                return Err(RefreshError::Unreachable(error.to_string()));
            }
            Err(_) => return Err(RefreshError::Refused),
        }
    };
    let refresh_token = response.refresh_token().map(|token| token.secret().clone());
    let Some(id_token) = response.id_token() else {
        let url = user_info_url.ok_or(RefreshError::Refused)?;
        let claims = user_info(
            state,
            provider.policy,
            url,
            response.access_token().secret(),
            &record.subject,
        )
        .await?;
        return Ok(RefreshOutcome {
            claims,
            refresh_token,
        });
    };
    verify_id_token(state, provider, runtime, metadata, id_token, None)
        .await
        .map_err(|error| match error {
            TokenCheck::Invalid(_) => RefreshError::Refused,
            TokenCheck::Unreachable(message) => RefreshError::Unreachable(message),
        })?;
    let claims = jwt_payload(&id_token.to_string()).ok_or(RefreshError::Refused)?;
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if subject != record.subject
        || claims
            .get("iss")
            .and_then(Value::as_str)
            .is_some_and(|iss| iss.trim_end_matches('/') != runtime.issuer.trim_end_matches('/'))
    {
        return Err(RefreshError::Refused);
    }
    Ok(RefreshOutcome {
        claims,
        refresh_token,
    })
}

/// Whether an identity holds any permission in a tenant's access rules.
pub fn accepts_identity(access: &CompiledAccess, identity: &Identity) -> bool {
    let who = Who {
        identity: identity.clone(),
        session: None,
    };
    !access.permissions(&who).is_empty()
}
