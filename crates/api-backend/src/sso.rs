//! Tenant SSO: discovery, SAML 2.0 and OIDC sign-in.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use mttx_api::{
    GET_SSO_CALLBACK, GET_SSO_PROVIDERS, GET_SSO_START, POST_SSO_ACS, Sso, SsoCallbackQuery,
    SsoProviderInfo, SsoProvidersResponse,
};
use mttx_config::{SsoProtocol, Text};
use mttx_domain::{Email, SessionPrincipal, TenantId, Timestamp};
use ruse::{Body, Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use saml::{
    Binding, ConsumeResponse, DigestAlgorithm, Dispatch, Endpoint, IdpDescriptor, NameIdFormat,
    PeerCryptoPolicy, ReplayMode, ServiceProvider, ServiceProviderConfig, SignatureAlgorithm,
    SpLogoutSigning, SpLogoutWantSigned, SpWantSigned, SsoResponseBinding, SsoResponseEndpoint,
    StartLogin,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::auth::internal;
use crate::auth_ui::{create_browser_session_with, session_cookie};
use crate::oauth::parse_form;
use crate::state::ApiState;

const STATE_TTL_SECONDS: i64 = 600;

#[derive(Clone, Debug)]
struct ResolvedSaml {
    metadata_xml: Option<String>,
    metadata_url: Option<String>,
    issuer: Option<String>,
    sso_url: Option<String>,
    certificate: Option<String>,
    email_attribute: String,
    name_attribute: String,
}

#[derive(Clone, Debug)]
struct ResolvedOidc {
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    scopes: Vec<String>,
    email_claim: String,
    name_claim: String,
}

#[derive(Clone, Debug)]
struct ResolvedProvider {
    key: String,
    id: String,
    name: String,
    protocol: SsoProtocol,
    tenant_id: Option<TenantId>,
    tenant_name: Option<String>,
    allowed_domains: Vec<String>,
    saml: Option<ResolvedSaml>,
    oidc: Option<ResolvedOidc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SsoState {
    provider: String,
    nonce: String,
    pkce: Option<String>,
    next: String,
    enrollment: Option<String>,
    exp: i64,
}

fn sign_state(state: &ApiState, value: &SsoState) -> String {
    let payload = serde_json::to_vec(value).unwrap_or_default();
    let mac = state.crypto.hmac(b"mattrax sso state v1", &payload);
    format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload),
        URL_SAFE_NO_PAD.encode(mac)
    )
}

fn verify_state(state: &ApiState, token: &str) -> Option<SsoState> {
    let (payload, mac) = token.split_once('.')?;
    let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let mac = URL_SAFE_NO_PAD.decode(mac).ok()?;
    if !state
        .crypto
        .hmac_verify(b"mattrax sso state v1", &payload, &mac)
    {
        return None;
    }
    let value: SsoState = serde_json::from_slice(&payload).ok()?;
    if Timestamp::now().unix_timestamp() > value.exp {
        return None;
    }
    Some(value)
}

fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(value) if value.starts_with('/') && !value.starts_with("//") => value.to_owned(),
        _ => "/".to_owned(),
    }
}

async fn resolve_text(
    state: &ApiState,
    tenant: &TenantId,
    version: mttx_domain::DeploymentVersion,
    text: &Text,
    secrets: &HashMap<String, String>,
) -> Result<Option<String>, String> {
    match text {
        Text::Plain(value) => Ok(Some(value.clone())),
        Text::Secret { name } => {
            if let Some(value) = secrets.get(name.as_str()) {
                return Ok(Some(value.clone()));
            }
            let envelopes = state
                .depot
                .deployment_secrets(tenant, version)
                .await
                .map_err(|error| error.to_string())?;
            for (secret_name, envelope) in envelopes {
                if &secret_name == name {
                    let plaintext = state
                        .crypto
                        .decrypt(tenant, name, &envelope)
                        .map_err(|error| error.to_string())?;
                    return Ok(Some(plaintext));
                }
            }
            Err(format!("SSO secret '{name}' is missing"))
        }
    }
}

async fn secret_map(
    state: &ApiState,
    tenant: &TenantId,
    version: mttx_domain::DeploymentVersion,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(envelopes) = state.depot.deployment_secrets(tenant, version).await {
        for (name, envelope) in envelopes {
            if let Ok(value) = state.crypto.decrypt(tenant, &name, &envelope) {
                map.insert(name.as_str().to_owned(), value);
            }
        }
    }
    map
}

async fn tenant_providers(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Vec<ResolvedProvider>, String> {
    let Some(record) = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(Vec::new());
    };
    let Some(version) = record.active_deployment else {
        return Ok(Vec::new());
    };
    let Some(config) = state.active_config(tenant, version).await? else {
        return Ok(Vec::new());
    };
    let Some(sso) = &config.tenant.sso else {
        return Ok(Vec::new());
    };
    let secrets = secret_map(state, tenant, version).await;
    let mut out = Vec::new();
    for provider in &sso.providers {
        if provider.id.trim().is_empty() {
            continue;
        }
        let key = format!("{tenant}~{}", provider.id);
        let name = match &provider.name {
            Some(text) => resolve_text(state, tenant, version, text, &secrets)
                .await?
                .unwrap_or_else(|| provider.id.clone()),
            None => provider.id.clone(),
        };
        let (saml, oidc) = match provider.protocol {
            SsoProtocol::Saml => {
                let Some(cfg) = &provider.saml else {
                    continue;
                };
                let resolve_opt = async |text: &Option<Text>| {
                    if let Some(text) = text {
                        resolve_text(state, tenant, version, text, &secrets).await
                    } else {
                        Ok(None)
                    }
                };
                let saml = ResolvedSaml {
                    metadata_xml: resolve_opt(&cfg.metadata).await?,
                    metadata_url: resolve_opt(&cfg.metadata_url).await?,
                    issuer: resolve_opt(&cfg.issuer).await?,
                    sso_url: resolve_opt(&cfg.sso_url).await?,
                    certificate: resolve_opt(&cfg.certificate).await?,
                    email_attribute: cfg
                        .email_attribute
                        .clone()
                        .unwrap_or_else(|| "email".to_owned()),
                    name_attribute: cfg
                        .name_attribute
                        .clone()
                        .unwrap_or_else(|| "name".to_owned()),
                };
                (Some(saml), None)
            }
            SsoProtocol::Oidc => {
                let Some(cfg) = &provider.oidc else {
                    continue;
                };
                let issuer = resolve_text(state, tenant, version, &cfg.issuer, &secrets)
                    .await?
                    .unwrap_or_default();
                let client_id = resolve_text(state, tenant, version, &cfg.client_id, &secrets)
                    .await?
                    .unwrap_or_default();
                let client_secret = if let Some(secret) = &cfg.client_secret {
                    resolve_text(state, tenant, version, secret, &secrets).await?
                } else {
                    None
                };
                let scopes = if cfg.scopes.is_empty() {
                    vec![
                        "openid".to_owned(),
                        "email".to_owned(),
                        "profile".to_owned(),
                    ]
                } else {
                    cfg.scopes.clone()
                };
                let oidc = ResolvedOidc {
                    issuer,
                    client_id,
                    client_secret,
                    scopes,
                    email_claim: cfg
                        .email_claim
                        .clone()
                        .unwrap_or_else(|| "email".to_owned()),
                    name_claim: cfg.name_claim.clone().unwrap_or_else(|| "name".to_owned()),
                };
                (None, Some(oidc))
            }
        };
        out.push(ResolvedProvider {
            key,
            id: provider.id.clone(),
            name,
            protocol: provider.protocol,
            tenant_id: Some(tenant.clone()),
            tenant_name: Some(record.name.clone()),
            allowed_domains: provider
                .allowed_domains
                .iter()
                .map(|domain| domain.trim().to_ascii_lowercase())
                .filter(|domain| !domain.is_empty())
                .collect(),
            saml,
            oidc,
        });
    }
    Ok(out)
}

fn env_providers() -> Vec<ResolvedProvider> {
    let mut providers = Vec::new();
    let domains = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| {
                value
                    .split(',')
                    .map(|domain| domain.trim().to_ascii_lowercase())
                    .filter(|domain| !domain.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let env = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if let (Some(issuer), Some(client_id)) =
        (env("MATTRAX_OIDC_ISSUER"), env("MATTRAX_OIDC_CLIENT_ID"))
    {
        providers.push(ResolvedProvider {
            key: "env~oidc".to_owned(),
            id: "oidc".to_owned(),
            name: env("MATTRAX_OIDC_NAME").unwrap_or_else(|| "SSO".to_owned()),
            protocol: SsoProtocol::Oidc,
            tenant_id: None,
            tenant_name: None,
            allowed_domains: domains("MATTRAX_OIDC_ALLOWED_DOMAINS"),
            saml: None,
            oidc: Some(ResolvedOidc {
                issuer,
                client_id,
                client_secret: env("MATTRAX_OIDC_CLIENT_SECRET"),
                scopes: vec![
                    "openid".to_owned(),
                    "email".to_owned(),
                    "profile".to_owned(),
                ],
                email_claim: "email".to_owned(),
                name_claim: "name".to_owned(),
            }),
        });
    }
    if env("MATTRAX_SAML_METADATA").is_some()
        || env("MATTRAX_SAML_METADATA_URL").is_some()
        || env("MATTRAX_SAML_SSO_URL").is_some()
    {
        providers.push(ResolvedProvider {
            key: "env~saml".to_owned(),
            id: "saml".to_owned(),
            name: env("MATTRAX_SAML_NAME").unwrap_or_else(|| "SSO".to_owned()),
            protocol: SsoProtocol::Saml,
            tenant_id: None,
            tenant_name: None,
            allowed_domains: domains("MATTRAX_SAML_ALLOWED_DOMAINS"),
            saml: Some(ResolvedSaml {
                metadata_xml: env("MATTRAX_SAML_METADATA"),
                metadata_url: env("MATTRAX_SAML_METADATA_URL"),
                issuer: env("MATTRAX_SAML_ISSUER"),
                sso_url: env("MATTRAX_SAML_SSO_URL"),
                certificate: env("MATTRAX_SAML_CERTIFICATE"),
                email_attribute: "email".to_owned(),
                name_attribute: "name".to_owned(),
            }),
            oidc: None,
        });
    }
    providers
}

fn domain_matches(provider: &ResolvedProvider, email: &Email) -> bool {
    if provider.allowed_domains.is_empty() {
        return true;
    }
    let Some((_, domain)) = email.as_str().split_once('@') else {
        return false;
    };
    let domain = domain.to_ascii_lowercase();
    provider
        .allowed_domains
        .iter()
        .any(|allowed| allowed == &domain)
}

async fn lookup_provider(state: &ApiState, key: &str) -> Result<Option<ResolvedProvider>, String> {
    if let Some(id) = key.strip_prefix("env~") {
        return Ok(env_providers()
            .into_iter()
            .find(|provider| provider.id == id));
    }
    let Some((tenant_raw, provider_id)) = key.split_once('~') else {
        return Ok(None);
    };
    let tenant = TenantId::parse(tenant_raw).map_err(|error| error.to_string())?;
    let providers = tenant_providers(state, &tenant).await?;
    Ok(providers
        .into_iter()
        .find(|provider| provider.id == provider_id))
}

pub(crate) async fn idp_allowed_for_tenant(state: &ApiState, tenant: &TenantId, idp: &str) -> bool {
    if idp.starts_with("env~") {
        return env_providers().iter().any(|provider| provider.key == idp);
    }
    match tenant_providers(state, tenant).await {
        Ok(providers) => providers
            .iter()
            .any(|provider| provider.key == idp && provider.tenant_id.as_ref() == Some(tenant)),
        Err(_) => false,
    }
}

fn provider_info(provider: &ResolvedProvider) -> SsoProviderInfo {
    SsoProviderInfo {
        key: provider.key.clone(),
        id: provider.id.clone(),
        name: provider.name.clone(),
        protocol: match provider.protocol {
            SsoProtocol::Saml => "saml".to_owned(),
            SsoProtocol::Oidc => "oidc".to_owned(),
        },
        tenant_id: provider.tenant_id.clone(),
        tenant_name: provider.tenant_name.clone(),
    }
}

pub fn sso(state: Arc<ApiState>) -> Group<Sso> {
    Group::<Sso>::new()
        .annotate(OpenAPI::Description(
            "Tenant SSO discovery and protocol endpoints.",
        ))
        .with(providers(Arc::clone(&state)))
        .with(start(Arc::clone(&state)))
        .with(acs(Arc::clone(&state)))
        .with(callback(state))
}

fn providers(state: Arc<ApiState>) -> Handled<Sso> {
    GET_SSO_PROVIDERS.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let Some(email) = req
                .query
                .email
                .as_deref()
                .and_then(|value| Email::parse(value.trim()).ok())
            else {
                return Ok(Responses::new(SsoProvidersResponse {
                    providers: Vec::new(),
                }));
            };
            let mut items = Vec::new();
            let tenants = state
                .depot
                .tenant_list_for(&email, false)
                .await
                .map_err(internal)?;
            for tenant in tenants {
                if let Ok(list) = tenant_providers(&state, &tenant.id).await {
                    for provider in list {
                        if domain_matches(&provider, &email) {
                            items.push(provider_info(&provider));
                        }
                    }
                }
            }
            for provider in env_providers() {
                if domain_matches(&provider, &email) {
                    items.push(provider_info(&provider));
                }
            }
            Ok::<_, Errors<()>>(Responses::new(SsoProvidersResponse { providers: items }))
        }
    })
}

fn raw_redirect(location: &str) -> http::Response<Body> {
    http::Response::builder()
        .status(StatusCode::FOUND)
        .header(http::header::LOCATION, location)
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn raw_html(status: StatusCode, html: String) -> http::Response<Body> {
    http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::from(html))
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn error_page(message: &str) -> http::Response<Body> {
    let escaped = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    raw_html(
        StatusCode::BAD_REQUEST,
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>Sign-in failed</title></head><body><h1>Sign-in failed</h1><p>{escaped}</p></body></html>"
        ),
    )
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

async fn idp_descriptor(saml: &ResolvedSaml) -> Result<IdpDescriptor, String> {
    let metadata = if let Some(xml) = &saml.metadata_xml {
        xml.clone()
    } else if let Some(url) = &saml.metadata_url {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| error.to_string())?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|error| format!("could not fetch SAML metadata: {error}"))?;
        if !response.status().is_success() {
            return Err("SAML metadata endpoint returned an error".to_owned());
        }
        response.text().await.map_err(|error| error.to_string())?
    } else {
        let issuer = saml
            .issuer
            .clone()
            .ok_or_else(|| "SAML provider needs metadata, metadata_url or issuer".to_owned())?;
        let sso_url = saml
            .sso_url
            .clone()
            .ok_or_else(|| "SAML provider needs an sso_url".to_owned())?;
        let cert = saml
            .certificate
            .as_deref()
            .ok_or_else(|| "SAML provider needs a signing certificate".to_owned())?
            .replace("-----BEGIN CERTIFICATE-----", "")
            .replace("-----END CERTIFICATE-----", "")
            .split_whitespace()
            .collect::<String>();
        format!(
            "<md:EntityDescriptor xmlns:md=\"urn:oasis:names:tc:SAML:2.0:metadata\" xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\" entityID=\"{}\"><md:IDPSSODescriptor protocolSupportEnumeration=\"urn:oasis:names:tc:SAML:2.0:protocol\"><md:KeyDescriptor use=\"signing\"><ds:KeyInfo><ds:X509Data><ds:X509Certificate>{}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor><md:SingleSignOnService Binding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect\" Location=\"{}\"/></md:IDPSSODescriptor></md:EntityDescriptor>",
            xml_escape(&issuer),
            cert,
            xml_escape(&sso_url)
        )
    };
    IdpDescriptor::from_metadata_xml(metadata.as_bytes()).map_err(|error| error.to_string())
}

fn service_provider(base: &str, key: &str) -> Result<ServiceProvider, String> {
    let acs = format!("{base}/auth/sso/{key}/acs");
    ServiceProvider::new(ServiceProviderConfig {
        entity_id: format!("{base}/auth/sso/{key}"),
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
        allow_unsolicited: true,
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
    .map_err(|error| error.to_string())
}

async fn discovery(oidc: &ResolvedOidc) -> Result<Value, String> {
    let url = format!(
        "{}/.well-known/openid-configuration",
        oidc.issuer.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("could not fetch OIDC discovery: {error}"))?;
    if !response.status().is_success() {
        return Err("OIDC discovery returned an error".to_owned());
    }
    response.json().await.map_err(|error| error.to_string())
}

fn start(state: Arc<ApiState>) -> Handled<Sso> {
    GET_SSO_START.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let key = req.path.provider.clone();
            let provider = match lookup_provider(&state, &key).await {
                Ok(Some(provider)) => provider,
                Ok(None) => return Ok(Responses::raw(error_page("unknown SSO provider"))),
                Err(error) => return Ok(Responses::raw(error_page(&error))),
            };
            let base = state
                .base_url(&req.raw().headers)
                .trim_end_matches('/')
                .to_owned();
            let next = safe_next(req.query.next.as_deref());
            let enrollment = req
                .query
                .enrollment
                .as_deref()
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            let pkce_verifier = URL_SAFE_NO_PAD.encode(rand_bytes(32));
            let nonce = URL_SAFE_NO_PAD.encode(rand_bytes(16));
            let sso_state = SsoState {
                provider: key.clone(),
                nonce: nonce.clone(),
                pkce: (provider.protocol == SsoProtocol::Oidc).then(|| pkce_verifier.clone()),
                next,
                enrollment,
                exp: Timestamp::now().unix_timestamp() + STATE_TTL_SECONDS,
            };
            let signed = sign_state(&state, &sso_state);
            match provider.protocol {
                SsoProtocol::Saml => {
                    let Some(saml) = &provider.saml else {
                        return Ok(Responses::raw(error_page("SAML is not configured")));
                    };
                    let idp = match idp_descriptor(saml).await {
                        Ok(idp) => idp,
                        Err(error) => return Ok(Responses::raw(error_page(&error))),
                    };
                    let sp = match service_provider(&base, &key) {
                        Ok(sp) => sp,
                        Err(error) => return Ok(Responses::raw(error_page(&error))),
                    };
                    let result = match sp.start_login(
                        &idp,
                        StartLogin {
                            relay_state: Some(&signed),
                            binding: Binding::HttpRedirect,
                            force_authn: false,
                            is_passive: false,
                            requested_name_id_format: Some(NameIdFormat::EmailAddress),
                            requested_authn_context: None,
                            acs_index: None,
                            acs_url: None,
                            response_binding: None,
                        },
                    ) {
                        Ok(result) => result,
                        Err(error) => return Ok(Responses::raw(error_page(&error.to_string()))),
                    };
                    let response = match result.dispatch {
                        Dispatch::Redirect(url) => raw_redirect(url.as_str()),
                        Dispatch::Post(form) => {
                            let input = form
                                .saml_request
                                .map(|value| {
                                    format!("<input type=\"hidden\" name=\"SAMLRequest\" value=\"{}\">", value.replace('"', "&quot;"))
                                })
                                .unwrap_or_default();
                            let relay = form
                                .relay_state
                                .map(|value| {
                                    format!("<input type=\"hidden\" name=\"RelayState\" value=\"{}\">", value.replace('"', "&quot;"))
                                })
                                .unwrap_or_default();
                            raw_html(
                                StatusCode::OK,
                                format!("<!doctype html><html><body onload=\"document.forms[0].submit()\"><form method=\"post\" action=\"{}\">{input}{relay}<noscript><button type=\"submit\">Continue</button></noscript></form></body></html>", form.action),
                            )
                        }
                    };
                    Ok::<_, Errors<()>>(Responses::raw(response))
                }
                SsoProtocol::Oidc => {
                    let Some(oidc) = &provider.oidc else {
                        return Ok(Responses::raw(error_page("OIDC is not configured")));
                    };
                    let discovery = match discovery(oidc).await {
                        Ok(value) => value,
                        Err(error) => return Ok(Responses::raw(error_page(&error))),
                    };
                    let Some(authorization_endpoint) = discovery
                        .get("authorization_endpoint")
                        .and_then(Value::as_str)
                    else {
                        return Ok(Responses::raw(error_page("OIDC discovery has no authorization_endpoint")));
                    };
                    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce_verifier.as_bytes()));
                    let redirect_uri = format!("{base}/auth/sso/{key}/callback");
                    let url = crate::oauth::append_query(
                        authorization_endpoint,
                        &[
                            ("response_type", "code"),
                            ("client_id", oidc.client_id.as_str()),
                            ("redirect_uri", redirect_uri.as_str()),
                            ("scope", &oidc.scopes.join(" ")),
                            ("state", signed.as_str()),
                            ("nonce", nonce.as_str()),
                            ("code_challenge", challenge.as_str()),
                            ("code_challenge_method", "S256"),
                        ],
                    );
                    Ok(Responses::raw(raw_redirect(&url)))
                }
            }
        }
    })
}

fn rand_bytes(len: usize) -> Vec<u8> {
    use rand::RngCore as _;
    let mut bytes = vec![0u8; len];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

async fn principal_for_email(
    state: &ApiState,
    tenant: &Option<TenantId>,
    email: &Email,
) -> SessionPrincipal {
    let Some(tenant) = tenant else {
        return SessionPrincipal::Account;
    };
    let Some(record) = state.depot.tenant_get(tenant).await.ok().flatten() else {
        return SessionPrincipal::User;
    };
    let Some(version) = record.active_deployment else {
        return SessionPrincipal::User;
    };
    let Some(config) = state.active_config(tenant, version).await.ok().flatten() else {
        return SessionPrincipal::User;
    };
    let is_account = config.accounts.iter().any(|account| {
        account
            .email
            .as_plain()
            .is_some_and(|value| value.eq_ignore_ascii_case(email.as_str()))
    });
    if is_account {
        SessionPrincipal::Account
    } else {
        SessionPrincipal::User
    }
}

async fn finish_login(
    state: &ApiState,
    provider: &ResolvedProvider,
    email_text: &str,
    name_text: Option<&str>,
    sso_state: &SsoState,
    headers: &http::HeaderMap,
) -> http::Response<Body> {
    let _ = name_text;
    let Ok(email) = Email::parse(email_text.trim()) else {
        return error_page("SSO did not return a valid email address");
    };
    if !domain_matches(provider, &email) {
        return error_page("this email domain is not allowed for this SSO provider");
    }
    let principal = principal_for_email(state, &provider.tenant_id, &email).await;
    let session =
        match create_browser_session_with(state, &email, principal, Some(provider.key.clone()))
            .await
        {
            Ok(session) => session,
            Err(_) => return error_page("could not create a browser session"),
        };
    let mut target = sso_state.next.clone();
    if let Some(enrollment) = sso_state
        .enrollment
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| sso_state.next.strip_prefix("/enroll/"))
        .map(|value| value.trim_start_matches("/enroll/").to_owned())
    {
        if !enrollment.contains('/') {
            target = format!("/enroll/{}", enrollment.trim_start_matches("/enroll/"));
        }
    }
    let mut builder = http::Response::builder()
        .status(StatusCode::FOUND)
        .header(http::header::LOCATION, target)
        .header(http::header::CACHE_CONTROL, "no-store");
    let _ = headers;
    builder = builder.header(
        http::header::SET_COOKIE,
        session_cookie(&session.id).to_header_value(),
    );
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn acs(state: Arc<ApiState>) -> Handled<Sso> {
    POST_SSO_ACS.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let key = req.path.provider.clone();
            let headers = req.raw().headers.clone();
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => return Ok(Responses::raw(error_page("could not read SAML response"))),
            };
            let form = match parse_form(&bytes) {
                Ok(form) => form,
                Err(error) => return Ok(Responses::raw(error_page(&error))),
            };
            let Some(relay_state) = form.get("RelayState") else {
                return Ok(Responses::raw(error_page("missing SAML RelayState")));
            };
            let Some(sso_state) = verify_state(&state, relay_state) else {
                return Ok(Responses::raw(error_page("invalid or expired SSO state")));
            };
            if sso_state.provider != key {
                return Ok(Responses::raw(error_page(
                    "SSO state does not match provider",
                )));
            }
            let Some(saml_response_b64) = form.get("SAMLResponse") else {
                return Ok(Responses::raw(error_page("missing SAMLResponse")));
            };
            let response_xml = match base64::engine::general_purpose::STANDARD
                .decode(saml_response_b64)
                .or_else(|_| URL_SAFE_NO_PAD.decode(saml_response_b64))
            {
                Ok(bytes) => bytes,
                Err(_) => return Ok(Responses::raw(error_page("invalid SAMLResponse encoding"))),
            };
            let provider = match lookup_provider(&state, &key).await {
                Ok(Some(provider)) => provider,
                _ => return Ok(Responses::raw(error_page("unknown SSO provider"))),
            };
            let Some(saml) = &provider.saml else {
                return Ok(Responses::raw(error_page("SAML is not configured")));
            };
            let base = state.base_url(&headers).trim_end_matches('/').to_owned();
            let idp = match idp_descriptor(saml).await {
                Ok(idp) => idp,
                Err(error) => return Ok(Responses::raw(error_page(&error))),
            };
            let sp = match service_provider(&base, &key) {
                Ok(sp) => sp,
                Err(error) => return Ok(Responses::raw(error_page(&error))),
            };
            let acs_url = format!("{base}/auth/sso/{key}/acs");
            let identity = match sp.consume_response(ConsumeResponse {
                idp: &idp,
                peer_crypto_policy: None,
                saml_response: &response_xml,
                binding: SsoResponseBinding::HttpPost,
                relay_state: Some(relay_state),
                tracker: None,
                expected_destination: &acs_url,
                now: SystemTime::now(),
                clock_skew: Duration::from_secs(60),
                replay_cache: None,
                replay_mode: ReplayMode::All,
                holder_of_key_cert: None,
            }) {
                Ok(identity) => identity,
                Err(error) => return Ok(Responses::raw(error_page(&error.to_string()))),
            };
            {
                let assertion_id = identity.assertion_id().to_owned();
                let mut replays = state
                    .oauth
                    .sso_replays
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if replays.contains_key(&assertion_id) {
                    return Ok(Responses::raw(error_page("SAML assertion replay detected")));
                }
                replays.insert(assertion_id, Instant::now());
            }
            let attr = |name: &str| -> Option<String> {
                identity
                    .attributes()
                    .iter()
                    .find(|attribute| {
                        attribute.name.eq_ignore_ascii_case(name)
                            || attribute
                                .friendly_name
                                .as_deref()
                                .is_some_and(|friendly| friendly.eq_ignore_ascii_case(name))
                            || (name.eq_ignore_ascii_case("email")
                                && attribute
                                    .friendly_name
                                    .as_deref()
                                    .is_some_and(|friendly| friendly.eq_ignore_ascii_case("mail")))
                    })
                    .and_then(|attribute| attribute.values.first())
                    .cloned()
            };
            let email = attr(&saml.email_attribute)
                .or_else(|| {
                    identity
                        .name_id()
                        .value
                        .contains('@')
                        .then(|| identity.name_id().value.clone())
                })
                .unwrap_or_default();
            let name = attr(&saml.name_attribute);
            let response = finish_login(
                &state,
                &provider,
                &email,
                name.as_deref(),
                &sso_state,
                &headers,
            )
            .await;
            Ok(Responses::raw(response))
        }
    })
}

fn callback(state: Arc<ApiState>) -> Handled<Sso> {
    GET_SSO_CALLBACK.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let key = req.path.provider.clone();
            let headers = req.raw().headers.clone();
            let query: &SsoCallbackQuery = &req.query;
            if let Some(error) = query.error.as_deref() {
                return Ok(Responses::raw(error_page(&format!(
                    "identity provider returned an error: {error}"
                ))));
            }
            let Some(state_param) = query.state.as_deref() else {
                return Ok(Responses::raw(error_page("missing OIDC state")));
            };
            let Some(sso_state) = verify_state(&state, state_param) else {
                return Ok(Responses::raw(error_page("invalid or expired SSO state")));
            };
            if sso_state.provider != key {
                return Ok(Responses::raw(error_page(
                    "SSO state does not match provider",
                )));
            }
            let Some(code) = query.code.as_deref() else {
                return Ok(Responses::raw(error_page("missing authorization code")));
            };
            let provider = match lookup_provider(&state, &key).await {
                Ok(Some(provider)) => provider,
                _ => return Ok(Responses::raw(error_page("unknown SSO provider"))),
            };
            let Some(oidc) = &provider.oidc else {
                return Ok(Responses::raw(error_page("OIDC is not configured")));
            };
            let discovery = match discovery(oidc).await {
                Ok(value) => value,
                Err(error) => return Ok(Responses::raw(error_page(&error))),
            };
            let Some(token_endpoint) = discovery.get("token_endpoint").and_then(Value::as_str)
            else {
                return Ok(Responses::raw(error_page(
                    "OIDC discovery has no token_endpoint",
                )));
            };
            let Some(jwks_uri) = discovery.get("jwks_uri").and_then(Value::as_str) else {
                return Ok(Responses::raw(error_page("OIDC discovery has no jwks_uri")));
            };
            let base = state.base_url(&headers).trim_end_matches('/').to_owned();
            let redirect_uri = format!("{base}/auth/sso/{key}/callback");
            let client = match reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
            {
                Ok(client) => client,
                Err(_) => return Ok(Responses::raw(error_page("could not create HTTP client"))),
            };
            let mut form: Vec<(&str, &str)> = vec![
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect_uri.as_str()),
                ("client_id", oidc.client_id.as_str()),
            ];
            if let Some(secret) = oidc.client_secret.as_deref() {
                form.push(("client_secret", secret));
            }
            if let Some(verifier) = sso_state.pkce.as_deref() {
                form.push(("code_verifier", verifier));
            }
            let token_response = match client.post(token_endpoint).form(&form).send().await {
                Ok(response) if response.status().is_success() => response,
                _ => return Ok(Responses::raw(error_page("OIDC token exchange failed"))),
            };
            let token_value: Value = match token_response.json().await {
                Ok(value) => value,
                Err(_) => return Ok(Responses::raw(error_page("invalid OIDC token response"))),
            };
            let Some(id_token) = token_value.get("id_token").and_then(Value::as_str) else {
                return Ok(Responses::raw(error_page("OIDC response has no id_token")));
            };
            let header = match decode_header(id_token) {
                Ok(header) => header,
                Err(_) => return Ok(Responses::raw(error_page("invalid id_token header"))),
            };
            if !matches!(header.alg, Algorithm::RS256 | Algorithm::ES256) {
                return Ok(Responses::raw(error_page("unsupported id_token algorithm")));
            }
            let jwks: JwkSet = match client.get(jwks_uri).send().await {
                Ok(response) if response.status().is_success() => match response.json().await {
                    Ok(jwks) => jwks,
                    Err(_) => return Ok(Responses::raw(error_page("invalid OIDC JWKS"))),
                },
                _ => return Ok(Responses::raw(error_page("could not fetch OIDC JWKS"))),
            };
            let Some(jwk) = jwks
                .keys
                .iter()
                .find(|jwk| jwk.common.key_id.as_deref() == header.kid.as_deref())
                .or_else(|| jwks.keys.first())
            else {
                return Ok(Responses::raw(error_page("OIDC JWKS has no key")));
            };
            let Ok(key) = DecodingKey::from_jwk(jwk) else {
                return Ok(Responses::raw(error_page("invalid OIDC signing key")));
            };
            let mut validation = Validation::new(header.alg);
            validation.set_audience(&[oidc.client_id.as_str()]);
            validation.set_issuer(&[oidc.issuer.as_str()]);
            validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
            let claims = match decode::<HashMap<String, Value>>(id_token, &key, &validation) {
                Ok(data) => data.claims,
                Err(error) => return Ok(Responses::raw(error_page(&error.to_string()))),
            };
            if claims
                .get("nonce")
                .and_then(Value::as_str)
                .is_none_or(|nonce| nonce != sso_state.nonce)
            {
                return Ok(Responses::raw(error_page("OIDC nonce did not match")));
            }
            if claims.get("email_verified").and_then(Value::as_bool) != Some(true) {
                return Ok(Responses::raw(error_page("OIDC email is not verified")));
            }
            let email = claims
                .get(&oidc.email_claim)
                .or_else(|| claims.get("email"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let name = claims
                .get(&oidc.name_claim)
                .or_else(|| claims.get("name"))
                .and_then(Value::as_str);
            let response = finish_login(&state, &provider, email, name, &sso_state, &headers).await;
            Ok(Responses::raw(response))
        }
    })
}
