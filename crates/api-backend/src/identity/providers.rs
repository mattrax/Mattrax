//! The sign-in providers a server compiles, each with the runtime it signs in with.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use mttx_api::SignInProtocol;
use mttx_config_schema::{
    MATTRAX_PROVIDER, OidcConfig, Provider, Text, mattrax_identity, oidc_identity,
    parse_max_session_age,
};
use mttx_domain::{SecretRef, Timestamp};
use mttx_egress::Policy;
use quick_xml::events::Event;
use saml::IdpDescriptor;
use sha2::{Digest as _, Sha256 as Sha256Hasher};

use crate::util::time::timestamp;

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

/// The protocol a provider speaks, with what it needs to sign in.
#[derive(Clone, Debug)]
pub enum Protocol {
    Oidc(OidcRuntime),
    Saml(SamlRuntime),
}

impl Protocol {
    pub fn oidc(&self) -> Option<&OidcRuntime> {
        match self {
            Self::Oidc(runtime) => Some(runtime),
            Self::Saml(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OidcRuntime {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub authorization_params: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub enum SamlRuntime {
    /// Fetched when needed. Its identity is the URL.
    MetadataUrl(String),
    /// Parsed once. Its identity includes the certificates.
    Inline(Arc<IdpDescriptor>),
}

/// A sign-in provider, ready to start or finish a sign-in.
#[derive(Clone, Debug)]
pub struct ProviderRuntime {
    /// `mattrax` for Mattrax SSO, or the tenant provider's `id`.
    pub id: String,
    pub name: String,
    /// The identity key.
    pub identity: String,
    pub max_session_age: u64,
    /// Fetch policy: `Trusted` for Mattrax SSO, `Safe` for tenants.
    pub policy: Policy,
    pub protocol: Protocol,
}

impl ProviderRuntime {
    pub fn sign_in_protocol(&self) -> SignInProtocol {
        match self.protocol {
            Protocol::Oidc(_) => SignInProtocol::Oidc,
            Protocol::Saml(_) => SignInProtocol::Saml,
        }
    }
}

/// Mattrax SSO, the built-in `mattrax` provider: issuer Cloud Services' URL,
/// client ID the server key's ID. Its client secret comes from Cloud Services'
/// `hello` reply, so it isn't part of the runtime.
pub fn mattrax_runtime(services_url: &str, key_id: &str) -> ProviderRuntime {
    ProviderRuntime {
        id: MATTRAX_PROVIDER.to_owned(),
        name: "Mattrax SSO".to_owned(),
        identity: mattrax_identity(services_url, key_id),
        max_session_age: DEFAULT_MAX_SESSION_AGE,
        policy: Policy::Trusted,
        protocol: Protocol::Oidc(OidcRuntime {
            issuer: services_url.to_owned(),
            client_id: key_id.to_owned(),
            client_secret: None,
            authorization_params: BTreeMap::new(),
        }),
    }
}

/// Parses IdP metadata, refusing aggregates and documents past their
/// `validUntil`.
pub(crate) fn parse_saml_metadata(xml: &[u8]) -> Result<IdpDescriptor, String> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element))
                if element.name().local_name().as_ref() == "EntityDescriptor" =>
            {
                break;
            }
            Ok(Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::Text(_)) => {}
            Ok(Event::Eof) => return Err("SAML metadata has no EntityDescriptor".to_owned()),
            Ok(_) => return Err("SAML metadata must be a single EntityDescriptor".to_owned()),
            Err(error) => return Err(format!("SAML metadata is not valid XML: {error}")),
        }
    }
    IdpDescriptor::from_metadata_xml(xml).map_err(|error| error.to_string())
}

/// Refuses metadata past its `validUntil`.
pub(crate) fn current(descriptor: &IdpDescriptor, now: SystemTime) -> Result<(), String> {
    if let Some(valid_until) = descriptor.valid_until
        && valid_until <= now
    {
        return Err("the SAML metadata is past its validUntil".to_owned());
    }
    Ok(())
}

/// Parses inline SAML metadata, with its identity key:
/// `saml:{entity_id}#{sha256 of the sorted signing certificates}`.
pub(crate) fn saml_inline(xml: &str, now: SystemTime) -> Result<(IdpDescriptor, String), String> {
    let descriptor = parse_saml_metadata(xml.as_bytes())?;
    current(&descriptor, now)?;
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
    Ok((descriptor, identity))
}

pub fn resolve_text(text: &Text, secrets: &BTreeMap<SecretRef, String>) -> Result<String, String> {
    match text {
        Text::Plain(value) => Ok(value.clone()),
        Text::Secret { name, version } => {
            let reference = SecretRef::new(name.clone(), *version);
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

/// A tenant's sign-in provider, ready to sign in with, and the `validUntil` of
/// its inline SAML metadata. Token providers have none.
pub fn tenant_runtime(
    provider: &Provider,
    secrets: &BTreeMap<SecretRef, String>,
    now: SystemTime,
) -> Result<(ProviderRuntime, Option<Timestamp>), String> {
    let (protocol, identity, valid_until) = if let Some(saml) = &provider.saml {
        match (&saml.metadata_url, &saml.metadata) {
            (Some(url), None) => {
                let url = resolve_text(url, secrets)?;
                (
                    Protocol::Saml(SamlRuntime::MetadataUrl(url.clone())),
                    format!("saml:{url}"),
                    None,
                )
            }
            (None, Some(xml)) => {
                let (descriptor, identity) = saml_inline(&resolve_text(xml, secrets)?, now)?;
                let valid_until = descriptor.valid_until.and_then(timestamp);
                (
                    Protocol::Saml(SamlRuntime::Inline(Arc::new(descriptor))),
                    identity,
                    valid_until,
                )
            }
            _ => return Err("SAML needs exactly one of metadata and metadata_url".to_owned()),
        }
    } else if let Some(oidc_config) = &provider.oidc
        && let Some(client_id) = &oidc_config.client_id
    {
        let runtime = oidc_runtime(oidc_config, client_id, secrets)?;
        let identity = oidc_identity(&runtime.issuer, &runtime.client_id);
        (Protocol::Oidc(runtime), identity, None)
    } else {
        return Err("the provider has neither saml nor oidc".to_owned());
    };
    let runtime = ProviderRuntime {
        id: provider.id.clone(),
        name: resolve_opt(&provider.name, secrets)?.unwrap_or_else(|| provider.id.clone()),
        identity,
        max_session_age: max_session_age(provider),
        policy: Policy::Safe,
        protocol,
    };
    Ok((runtime, valid_until))
}

pub(crate) fn oidc_runtime(
    config: &OidcConfig,
    client_id: &str,
    secrets: &BTreeMap<SecretRef, String>,
) -> Result<OidcRuntime, String> {
    Ok(OidcRuntime {
        issuer: config.issuer.clone(),
        client_id: client_id.to_owned(),
        client_secret: resolve_opt(&config.client_secret, secrets)?,
        authorization_params: config.authorization_params.clone().into_iter().collect(),
    })
}
