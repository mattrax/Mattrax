//! Tenant SSO: discovery, SAML 2.0 and OIDC sign-in.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use mttx_api::{
    GET_SSO_CALLBACK, GET_SSO_PROVIDERS, GET_SSO_START, POST_SSO_ACS, Sso, SsoCallbackQuery,
    SsoProviderInfo, SsoProvidersResponse, SsoStartQuery,
};
use mttx_config_schema::{ResolvedConfig, SsoProtocol, Text};
use mttx_domain::{Email, SecretRef, SessionPrincipal, TenantId, Timestamp};
use ruse::{Body, Errors, Group, Handled, Responses, SameSite, StatusCode};
use ruse_openapi::OpenAPI;
use saml::{
    Binding, ConsumeResponse, DigestAlgorithm, Dispatch, Endpoint, IdpDescriptor, LoginTracker,
    NameIdFormat, PeerCryptoPolicy, ReplayMode, ServiceProvider, ServiceProviderConfig,
    SignatureAlgorithm, SpLogoutSigning, SpLogoutWantSigned, SpWantSigned, SsoResponseBinding,
    SsoResponseEndpoint, StartLogin,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::auth::client_ip;
use crate::auth_ui::{check_rate, cookie_value, create_browser_session_with, session_cookie};
use crate::crypto;
use crate::http_util::OrInternal as _;
use crate::http_util::{build, env_trimmed};
use crate::oauth::{parse_form, redirect_response};
use crate::state::ApiState;

const STATE_TTL_SECONDS: i64 = 600;

fn system_time(timestamp: Timestamp) -> SystemTime {
    let seconds = timestamp.unix_timestamp();
    if seconds >= 0 {
        UNIX_EPOCH + Duration::from_secs(seconds as u64)
    } else {
        UNIX_EPOCH - Duration::from_secs(seconds.unsigned_abs())
    }
}

#[derive(Clone, Debug)]
struct ResolvedSaml {
    metadata_xml: Option<String>,
    metadata_url: Option<String>,
    issuer: Option<String>,
    sso_url: Option<String>,
    certificate: Option<String>,
    email_attribute: String,
}

#[derive(Clone, Debug)]
struct ResolvedOidc {
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    scopes: Vec<String>,
    email_claim: String,
}

#[derive(Clone, Debug)]
struct ResolvedProvider {
    key: String,
    id: String,
    name: String,
    protocol: SsoProtocol,
    tenant_id: Option<TenantId>,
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
    #[serde(default)]
    saml_tracker: Option<String>,
    browser: String,
}

const BROWSER_COOKIE: &str = "mttx_sso";
const BROWSER_COOKIE_PATH: &str = "/auth/sso/";

/// A cookie that ties an SSO sign-in to the browser that started it. A SAML
/// response arrives in a cross-site POST, which only carries a
/// `SameSite=None` cookie.
fn browser_cookie(value: &str, protocol: SsoProtocol, max_age: Duration) -> ruse::Cookie {
    ruse::Cookie::new(BROWSER_COOKIE, value)
        .path(BROWSER_COOKIE_PATH)
        .http_only(true)
        .secure(true)
        .same_site(match protocol {
            SsoProtocol::Saml => SameSite::None,
            SsoProtocol::Oidc => SameSite::Lax,
        })
        .max_age(max_age)
}

fn browser_hash(value: &str) -> String {
    hex::encode(crypto::hash_secret(value))
}

fn verify_browser(headers: &http::HeaderMap, sso_state: &SsoState) -> Result<(), String> {
    let matches = cookie_value(headers, BROWSER_COOKIE).is_some_and(|value| {
        crypto::constant_time_eq(
            browser_hash(&value).as_bytes(),
            sso_state.browser.as_bytes(),
        )
    });
    if matches {
        Ok(())
    } else {
        Err("this sign-in was started in a different browser; start again".to_owned())
    }
}

fn with_cookie(mut response: http::Response<Body>, cookie: &ruse::Cookie) -> http::Response<Body> {
    response
        .headers_mut()
        .append(http::header::SET_COOKIE, cookie.to_header_value());
    response
}

const SAML_TRACKER_KEY_INFO: &[u8] = b"mattrax saml login tracker v1";

fn saml_tracker_key(state: &ApiState) -> [u8; 32] {
    state
        .crypto
        .hmac(SAML_TRACKER_KEY_INFO, b"login tracker key")
}

fn attach_relay_state(dispatch: Dispatch, relay_state: &str) -> Result<Dispatch, String> {
    match dispatch {
        Dispatch::Redirect(mut url) => {
            url.query_pairs_mut().append_pair("RelayState", relay_state);
            Ok(Dispatch::Redirect(url))
        }
        Dispatch::Post(mut form) => {
            form.relay_state = Some(relay_state.to_owned());
            Ok(Dispatch::Post(form))
        }
    }
}

const SSO_STATE_KEY_INFO: &[u8] = b"mattrax sso state v1";

fn sign_state(state: &ApiState, value: &SsoState) -> Result<String, String> {
    state
        .crypto
        .sign_envelope(SSO_STATE_KEY_INFO, value)
        .map_err(|error| error.to_string())
}

fn verify_state(state: &ApiState, token: &str) -> Option<SsoState> {
    let value: SsoState = state.crypto.verify_envelope(SSO_STATE_KEY_INFO, token)?;
    if state.now().unix_timestamp() > value.exp {
        return None;
    }
    Some(value)
}

/// A same-origin path to return to after sign-in, or `/`. Browsers read a
/// backslash as a slash, so `/\evil.example` is protocol-relative too.
fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(value)
            if value.starts_with('/')
                && !value.starts_with("//")
                && !value.contains('\\')
                && !value.chars().any(char::is_control) =>
        {
            value.to_owned()
        }
        _ => "/".to_owned(),
    }
}

fn resolve_text(text: &Text, secrets: &HashMap<SecretRef, String>) -> Result<String, String> {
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
    secrets: &HashMap<SecretRef, String>,
) -> Result<Option<String>, String> {
    text.as_ref()
        .map(|text| resolve_text(text, secrets))
        .transpose()
}

fn default_scopes() -> Vec<String> {
    ["openid", "email", "profile"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn parse_domains(definitions: impl IntoIterator<Item = String>) -> Vec<String> {
    definitions
        .into_iter()
        .filter_map(|value| {
            let value = value.trim().to_ascii_lowercase();
            (!value.is_empty()).then_some(value)
        })
        .collect()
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
    let secrets = crate::deployment_secrets::load_secret_map(state, tenant, version).await?;
    let mut out = Vec::new();
    for provider in &sso.providers {
        if provider.id.trim().is_empty() {
            continue;
        }
        let key = format!("{tenant}~{}", provider.id);
        let name = match &provider.name {
            Some(text) => resolve_text(text, &secrets)?,
            None => provider.id.clone(),
        };
        let (saml, oidc) = match provider.protocol {
            SsoProtocol::Saml => {
                let Some(cfg) = &provider.saml else {
                    continue;
                };
                let saml = ResolvedSaml {
                    metadata_xml: resolve_opt(&cfg.metadata, &secrets)?,
                    metadata_url: resolve_opt(&cfg.metadata_url, &secrets)?,
                    issuer: resolve_opt(&cfg.issuer, &secrets)?,
                    sso_url: resolve_opt(&cfg.sso_url, &secrets)?,
                    certificate: resolve_opt(&cfg.certificate, &secrets)?,
                    email_attribute: cfg
                        .email_attribute
                        .clone()
                        .unwrap_or_else(|| "email".to_owned()),
                };
                (Some(saml), None)
            }
            SsoProtocol::Oidc => {
                let Some(cfg) = &provider.oidc else {
                    continue;
                };
                let oidc = ResolvedOidc {
                    issuer: resolve_text(&cfg.issuer, &secrets)?,
                    client_id: resolve_text(&cfg.client_id, &secrets)?,
                    client_secret: resolve_opt(&cfg.client_secret, &secrets)?,
                    scopes: if cfg.scopes.is_empty() {
                        default_scopes()
                    } else {
                        cfg.scopes.clone()
                    },
                    email_claim: cfg
                        .email_claim
                        .clone()
                        .unwrap_or_else(|| "email".to_owned()),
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
            allowed_domains: parse_domains(provider.allowed_domains.iter().cloned()),
            saml,
            oidc,
        });
    }
    Ok(out)
}

fn env_providers() -> Vec<ResolvedProvider> {
    let mut providers = Vec::new();
    let domains = |name: &str| {
        parse_domains(
            std::env::var(name)
                .unwrap_or_default()
                .split(',')
                .map(str::to_owned),
        )
    };
    if let (Some(issuer), Some(client_id)) = (
        env_trimmed("MATTRAX_OIDC_ISSUER"),
        env_trimmed("MATTRAX_OIDC_CLIENT_ID"),
    ) {
        providers.push(ResolvedProvider {
            key: "env~oidc".to_owned(),
            id: "oidc".to_owned(),
            name: env_trimmed("MATTRAX_OIDC_NAME").unwrap_or_else(|| "SSO".to_owned()),
            protocol: SsoProtocol::Oidc,
            tenant_id: None,
            allowed_domains: domains("MATTRAX_OIDC_ALLOWED_DOMAINS"),
            saml: None,
            oidc: Some(ResolvedOidc {
                issuer,
                client_id,
                client_secret: env_trimmed("MATTRAX_OIDC_CLIENT_SECRET"),
                scopes: default_scopes(),
                email_claim: "email".to_owned(),
            }),
        });
    }
    if env_trimmed("MATTRAX_SAML_METADATA").is_some()
        || env_trimmed("MATTRAX_SAML_METADATA_URL").is_some()
        || env_trimmed("MATTRAX_SAML_SSO_URL").is_some()
    {
        providers.push(ResolvedProvider {
            key: "env~saml".to_owned(),
            id: "saml".to_owned(),
            name: env_trimmed("MATTRAX_SAML_NAME").unwrap_or_else(|| "SSO".to_owned()),
            protocol: SsoProtocol::Saml,
            tenant_id: None,
            allowed_domains: domains("MATTRAX_SAML_ALLOWED_DOMAINS"),
            saml: Some(ResolvedSaml {
                metadata_xml: env_trimmed("MATTRAX_SAML_METADATA"),
                metadata_url: env_trimmed("MATTRAX_SAML_METADATA_URL"),
                issuer: env_trimmed("MATTRAX_SAML_ISSUER"),
                sso_url: env_trimmed("MATTRAX_SAML_SSO_URL"),
                certificate: env_trimmed("MATTRAX_SAML_CERTIFICATE"),
                email_attribute: "email".to_owned(),
            }),
            oidc: None,
        });
    }
    providers
}

fn email_domain(email: &Email) -> Option<String> {
    email
        .as_str()
        .split_once('@')
        .map(|(_, domain)| domain.to_ascii_lowercase())
}

fn domain_matches(provider: &ResolvedProvider, email: &Email) -> bool {
    if provider.allowed_domains.is_empty() {
        return true;
    }
    email_domain(email).is_some_and(|domain| provider.allowed_domains.contains(&domain))
}

/// Record which email domains the tenant's providers are offered for, so
/// sign-in discovery can find them without loading every tenant.
pub async fn sync_sso_domains(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<(), String> {
    let domains = config
        .tenant
        .sso
        .iter()
        .flat_map(|sso| &sso.providers)
        .flat_map(|provider| parse_domains(provider.allowed_domains.iter().cloned()))
        .collect::<Vec<_>>();
    state
        .depot
        .tenant_sso_domains_set(tenant, &domains)
        .await
        .map_err(|error| error.to_string())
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

/// Whether a session's provider belongs to a tenant rather than the server.
pub(crate) fn is_tenant_provider(idp: &str) -> bool {
    !idp.starts_with("env~")
}

pub(crate) async fn idp_allowed_for_tenant(state: &ApiState, tenant: &TenantId, idp: &str) -> bool {
    if !is_tenant_provider(idp) {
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
        protocol: provider.protocol,
    }
}

pub fn sso(state: Arc<ApiState>) -> Group<Sso> {
    Group::<Sso>::new()
        // Internal to the first-party sign-in flow, not part of the public API.
        .annotate_endpoints(OpenAPI::Exclude(true))
        .annotate(OpenAPI::Description(
            "Sign in through a SAML or OpenID Connect identity provider.",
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
            let ip = client_ip(&req.raw().headers);
            check_rate::<()>(
                &state,
                &format!("sso-providers:{ip}"),
                60,
                "too many sign-in lookups from this address",
            )?;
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
            let Some(domain) = email_domain(&email) else {
                return Ok(Responses::new(SsoProvidersResponse {
                    providers: Vec::new(),
                }));
            };
            let tenants = state
                .depot
                .tenant_list_by_sso_domain(&domain)
                .await
                .or_internal()?;
            let mut providers = Vec::new();
            for tenant in tenants {
                providers.extend(
                    tenant_providers(&state, &tenant)
                        .await
                        .or_internal()?
                        .into_iter()
                        .filter(|provider| provider.allowed_domains.contains(&domain)),
                );
            }
            providers.extend(
                env_providers()
                    .into_iter()
                    .filter(|provider| domain_matches(provider, &email)),
            );
            let items = providers.iter().map(provider_info).collect();
            Ok::<_, Errors<()>>(Responses::new(SsoProvidersResponse { providers: items }))
        }
    })
}

fn raw_html(status: StatusCode, html: String) -> http::Response<Body> {
    build(
        status,
        &[
            ("content-type", "text/html; charset=utf-8"),
            ("cache-control", "no-store"),
        ],
        html,
    )
}

fn error_page(message: &str) -> http::Response<Body> {
    let escaped = xml_escape(message);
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

fn http_client() -> Result<reqwest::Client, String> {
    crate::install_tls_provider();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| error.to_string())
}

async fn idp_descriptor(saml: &ResolvedSaml) -> Result<IdpDescriptor, String> {
    let metadata = if let Some(xml) = &saml.metadata_xml {
        xml.clone()
    } else if let Some(url) = &saml.metadata_url {
        let client = http_client()?;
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
    let response = http_client()?
        .get(url)
        .send()
        .await
        .map_err(|error| format!("could not fetch OIDC discovery: {error}"))?;
    if !response.status().is_success() {
        return Err("OIDC discovery returned an error".to_owned());
    }
    response.json().await.map_err(|error| error.to_string())
}

fn hidden_input(name: &str, value: Option<String>) -> String {
    value
        .map(|value| {
            format!(
                "<input type=\"hidden\" name=\"{name}\" value=\"{}\">",
                value.replace('"', "&quot;")
            )
        })
        .unwrap_or_default()
}

async fn start_inner(
    state: &ApiState,
    key: &str,
    query: &SsoStartQuery,
    base: &str,
) -> Result<http::Response<Body>, String> {
    let provider = lookup_provider(state, key)
        .await?
        .ok_or_else(|| "unknown SSO provider".to_owned())?;
    let next = safe_next(query.next.as_deref());
    let enrollment = query
        .enrollment
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let pkce_verifier = URL_SAFE_NO_PAD.encode(crypto::random_bytes::<32>());
    let nonce = URL_SAFE_NO_PAD.encode(crypto::random_bytes::<16>());
    let exp = state.now().unix_timestamp() + STATE_TTL_SECONDS;
    let browser = crypto::generate_secret();
    let cookie = browser_cookie(
        &browser,
        provider.protocol,
        Duration::from_secs(STATE_TTL_SECONDS as u64),
    );
    let browser = browser_hash(&browser);
    let response = match provider.protocol {
        SsoProtocol::Saml => {
            let saml = provider
                .saml
                .as_ref()
                .ok_or_else(|| "SAML is not configured".to_owned())?;
            let idp = idp_descriptor(saml).await?;
            let sp = service_provider(base, key)?;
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
                .map_err(|error| error.to_string())?;
            let tracker = result
                .tracker
                .to_payload()
                .seal(&saml_tracker_key(state))
                .map_err(|error| error.to_string())?;
            let sso_state = SsoState {
                provider: key.to_owned(),
                nonce,
                pkce: None,
                next,
                enrollment,
                exp,
                saml_tracker: Some(tracker),
                browser,
            };
            let signed = sign_state(state, &sso_state)?;
            let dispatch = attach_relay_state(result.dispatch, &signed)?;
            match dispatch {
                Dispatch::Redirect(url) => redirect_response(url.as_str()),
                Dispatch::Post(form) => {
                    let input = hidden_input("SAMLRequest", form.saml_request);
                    let relay = hidden_input("RelayState", form.relay_state);
                    raw_html(
                        StatusCode::OK,
                        format!(
                            "<!doctype html><html><body onload=\"document.forms[0].submit()\"><form method=\"post\" action=\"{}\">{input}{relay}<noscript><button type=\"submit\">Continue</button></noscript></form></body></html>",
                            xml_escape(form.action.as_str())
                        ),
                    )
                }
            }
        }
        SsoProtocol::Oidc => {
            let oidc = provider
                .oidc
                .as_ref()
                .ok_or_else(|| "OIDC is not configured".to_owned())?;
            let discovery = discovery(oidc).await?;
            let authorization_endpoint = discovery
                .get("authorization_endpoint")
                .and_then(Value::as_str)
                .ok_or_else(|| "OIDC discovery has no authorization_endpoint".to_owned())?;
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce_verifier.as_bytes()));
            let redirect_uri = format!("{base}/auth/sso/{key}/callback");
            let sso_state = SsoState {
                provider: key.to_owned(),
                nonce: nonce.clone(),
                pkce: Some(pkce_verifier),
                next,
                enrollment,
                exp,
                saml_tracker: None,
                browser,
            };
            let signed = sign_state(state, &sso_state)?;
            let scope = oidc.scopes.join(" ");
            let mut params = vec![
                ("response_type", "code"),
                ("client_id", oidc.client_id.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("scope", scope.as_str()),
                ("state", signed.as_str()),
                ("nonce", nonce.as_str()),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
            ];
            if let Some(hint) = query
                .login_hint
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                params.push(("login_hint", hint));
            }
            let url = crate::auth::append_query(authorization_endpoint, &params);
            redirect_response(&url)
        }
    };
    Ok(with_cookie(response, &cookie))
}

fn start(state: Arc<ApiState>) -> Handled<Sso> {
    GET_SSO_START.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let key = req.path.provider.clone();
            let base = state
                .base_url(&req.raw().headers)
                .trim_end_matches('/')
                .to_owned();
            let response = match start_inner(&state, &key, &req.query, &base).await {
                Ok(response) => response,
                Err(message) => error_page(&message),
            };
            Ok::<_, Errors<()>>(Responses::raw(response))
        }
    })
}

async fn principal_for_email(
    state: &ApiState,
    tenant: &Option<TenantId>,
    email: &Email,
) -> SessionPrincipal {
    let Some(tenant) = tenant else {
        return SessionPrincipal::Account;
    };
    let Some(config) = async {
        let record = state.depot.tenant_get(tenant).await.ok()??;
        let version = record.active_deployment?;
        state.active_config(tenant, version).await.ok()?
    }
    .await
    else {
        return SessionPrincipal::User;
    };
    if config.accounts.iter().any(|account| {
        account
            .email
            .as_plain()
            .is_some_and(|value| value.eq_ignore_ascii_case(email.as_str()))
    }) {
        SessionPrincipal::Account
    } else {
        SessionPrincipal::User
    }
}

async fn finish_login(
    state: &ApiState,
    provider: &ResolvedProvider,
    email_text: &str,
    sso_state: &SsoState,
) -> Result<http::Response<Body>, String> {
    let email = Email::parse(email_text.trim())
        .map_err(|_| "SSO did not return a valid email address".to_owned())?;
    if !domain_matches(provider, &email) {
        return Err("this email domain is not allowed for this SSO provider".to_owned());
    }
    let principal = principal_for_email(state, &provider.tenant_id, &email).await;
    let session = create_browser_session_with(state, &email, principal, Some(provider.key.clone()))
        .await
        .map_err(|_| "could not create a browser session".to_owned())?;
    let enrollment = sso_state
        .enrollment
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| sso_state.next.strip_prefix("/enroll/"));
    let target = match enrollment {
        Some(id) if !id.contains('/') => format!("/enroll/{}", id.trim_start_matches("/enroll/")),
        _ => sso_state.next.clone(),
    };
    let cookie = session_cookie(&session.id).to_string();
    let response = build(
        StatusCode::FOUND,
        &[
            ("location", &target),
            ("cache-control", "no-store"),
            ("set-cookie", &cookie),
        ],
        Body::empty(),
    );
    Ok(with_cookie(
        response,
        &browser_cookie("", provider.protocol, Duration::ZERO),
    ))
}

async fn acs_inner(
    state: &ApiState,
    key: &str,
    form: &HashMap<String, String>,
    headers: &http::HeaderMap,
    base: &str,
) -> Result<http::Response<Body>, String> {
    let relay_state = form
        .get("RelayState")
        .ok_or_else(|| "missing SAML RelayState".to_owned())?;
    let sso_state = verify_state(state, relay_state)
        .ok_or_else(|| "invalid or expired SSO state".to_owned())?;
    if sso_state.provider != key {
        return Err("SSO state does not match provider".to_owned());
    }
    verify_browser(headers, &sso_state)?;
    let saml_response_b64 = form
        .get("SAMLResponse")
        .ok_or_else(|| "missing SAMLResponse".to_owned())?;
    let response_xml = base64::engine::general_purpose::STANDARD
        .decode(saml_response_b64)
        .or_else(|_| URL_SAFE_NO_PAD.decode(saml_response_b64))
        .map_err(|_| "invalid SAMLResponse encoding".to_owned())?;
    let provider = lookup_provider(state, key)
        .await?
        .ok_or_else(|| "unknown SSO provider".to_owned())?;
    let saml = provider
        .saml
        .as_ref()
        .ok_or_else(|| "SAML is not configured".to_owned())?;
    let tracker_blob = sso_state
        .saml_tracker
        .as_deref()
        .ok_or_else(|| "missing SAML login tracker".to_owned())?;
    let tracker = LoginTracker::open(
        tracker_blob,
        &saml_tracker_key(state),
        SystemTime::now(),
        Duration::from_secs(STATE_TTL_SECONDS as u64),
    )
    .map_err(|error| format!("invalid SAML login tracker: {error}"))?;
    let idp = idp_descriptor(saml).await?;
    let sp = service_provider(base, key)?;
    let acs_url = format!("{base}/auth/sso/{key}/acs");
    let identity = sp
        .consume_response(ConsumeResponse {
            idp: &idp,
            peer_crypto_policy: None,
            saml_response: &response_xml,
            binding: SsoResponseBinding::HttpPost,
            relay_state: Some(relay_state),
            tracker: Some(&tracker),
            expected_destination: &acs_url,
            now: system_time(state.now()),
            clock_skew: Duration::from_secs(60),
            replay_cache: None,
            replay_mode: ReplayMode::All,
            holder_of_key_cert: None,
        })
        .map_err(|error| error.to_string())?;
    {
        let assertion_id = identity.assertion_id().to_owned();
        let now = state.now();
        if !state.oauth.sso_replays.insert_if_absent(
            assertion_id,
            now.add_seconds(STATE_TTL_SECONDS),
            now,
        ) {
            return Err("SAML assertion replay detected".to_owned());
        }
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
    finish_login(state, &provider, &email, &sso_state).await
}

fn acs(state: Arc<ApiState>) -> Handled<Sso> {
    POST_SSO_ACS.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let key = req.path.provider.clone();
            let headers = req.raw().headers.clone();
            let base = state.base_url(&headers).trim_end_matches('/').to_owned();
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Ok(Responses::raw(error_page("could not read SAML response")));
                }
            };
            let response = match parse_form(&bytes) {
                Ok(form) => match acs_inner(&state, &key, &form, &headers, &base).await {
                    Ok(response) => response,
                    Err(message) => error_page(&message),
                },
                Err(message) => error_page(&message),
            };
            Ok::<_, Errors<()>>(Responses::raw(response))
        }
    })
}

async fn callback_inner(
    state: &ApiState,
    key: &str,
    query: &SsoCallbackQuery,
    headers: &http::HeaderMap,
    base: &str,
) -> Result<http::Response<Body>, String> {
    if let Some(error) = query.error.as_deref() {
        return Err(format!("identity provider returned an error: {error}"));
    }
    let state_param = query
        .state
        .as_deref()
        .ok_or_else(|| "missing OIDC state".to_owned())?;
    let sso_state = verify_state(state, state_param)
        .ok_or_else(|| "invalid or expired SSO state".to_owned())?;
    if sso_state.provider != key {
        return Err("SSO state does not match provider".to_owned());
    }
    verify_browser(headers, &sso_state)?;
    let code = query
        .code
        .as_deref()
        .ok_or_else(|| "missing authorization code".to_owned())?;
    let provider = lookup_provider(state, key)
        .await?
        .ok_or_else(|| "unknown SSO provider".to_owned())?;
    let oidc = provider
        .oidc
        .as_ref()
        .ok_or_else(|| "OIDC is not configured".to_owned())?;
    let discovery = discovery(oidc).await?;
    let token_endpoint = discovery
        .get("token_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC discovery has no token_endpoint".to_owned())?;
    let jwks_uri = discovery
        .get("jwks_uri")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC discovery has no jwks_uri".to_owned())?;
    let redirect_uri = format!("{base}/auth/sso/{key}/callback");
    let client = http_client()?;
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
        _ => return Err("OIDC token exchange failed".to_owned()),
    };
    let token_value: Value = token_response
        .json()
        .await
        .map_err(|_| "invalid OIDC token response".to_owned())?;
    let id_token = token_value
        .get("id_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC response has no id_token".to_owned())?;
    let header = decode_header(id_token).map_err(|_| "invalid id_token header".to_owned())?;
    if !matches!(header.alg, Algorithm::RS256 | Algorithm::ES256) {
        return Err("unsupported id_token algorithm".to_owned());
    }
    let jwks: JwkSet = match client.get(jwks_uri).send().await {
        Ok(response) if response.status().is_success() => response
            .json()
            .await
            .map_err(|_| "invalid OIDC JWKS".to_owned())?,
        _ => return Err("could not fetch OIDC JWKS".to_owned()),
    };
    let jwk = jwks
        .keys
        .iter()
        .find(|jwk| jwk.common.key_id.as_deref() == header.kid.as_deref())
        .or_else(|| jwks.keys.first())
        .ok_or_else(|| "OIDC JWKS has no key".to_owned())?;
    let key = DecodingKey::from_jwk(jwk).map_err(|_| "invalid OIDC signing key".to_owned())?;
    let mut validation = Validation::new(header.alg);
    validation.set_audience(&[oidc.client_id.as_str()]);
    validation.set_issuer(&[oidc.issuer.as_str()]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let claims = decode::<HashMap<String, Value>>(id_token, &key, &validation)
        .map_err(|error| error.to_string())?
        .claims;
    if claims
        .get("nonce")
        .and_then(Value::as_str)
        .is_none_or(|nonce| nonce != sso_state.nonce)
    {
        return Err("OIDC nonce did not match".to_owned());
    }
    if claims.get("email_verified").and_then(Value::as_bool) != Some(true) {
        return Err("OIDC email is not verified".to_owned());
    }
    let email = claims
        .get(&oidc.email_claim)
        .or_else(|| claims.get("email"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    finish_login(state, &provider, email, &sso_state).await
}

fn callback(state: Arc<ApiState>) -> Handled<Sso> {
    GET_SSO_CALLBACK.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let key = req.path.provider.clone();
            let base = state
                .base_url(&req.raw().headers)
                .trim_end_matches('/')
                .to_owned();
            let response =
                match callback_inner(&state, &key, &req.query, &req.raw().headers, &base).await {
                    Ok(response) => response,
                    Err(message) => error_page(&message),
                };
            Ok::<_, Errors<()>>(Responses::raw(response))
        }
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use super::*;
    use crate::crypto::SecretCrypto;

    async fn api_state(key: u8) -> Arc<ApiState> {
        let dir = std::env::temp_dir().join(format!("mattrax-sso-test-{}", ulid::Ulid::generate()));
        let storage: Arc<dyn mttx_storage::Storage> = Arc::new(
            mttx_storage_fs::FsStorage::from_url(&format!("fs://{}", dir.display())).unwrap(),
        );
        let depot = mttx_depot_sqlite::SqliteDepot::connect("sqlite::memory:")
            .await
            .unwrap();
        ApiState::new(
            storage,
            Arc::new(depot),
            SecretCrypto::new([key; 32]),
            None,
            Some("http://mattrax.test".to_owned()),
            None,
            mttx_api::Registration::Disabled,
        )
    }

    fn sso_state(exp: i64) -> SsoState {
        SsoState {
            provider: "env~oidc".to_owned(),
            nonce: "nonce".to_owned(),
            pkce: Some("verifier".to_owned()),
            next: "/".to_owned(),
            enrollment: None,
            exp,
            saml_tracker: None,
            browser: browser_hash("browser"),
        }
    }

    fn provider(allowed_domains: &[&str]) -> ResolvedProvider {
        ResolvedProvider {
            key: "env~oidc".to_owned(),
            id: "oidc".to_owned(),
            name: "SSO".to_owned(),
            protocol: SsoProtocol::Oidc,
            tenant_id: None,
            allowed_domains: parse_domains(allowed_domains.iter().map(|d| (*d).to_owned())),
            saml: None,
            oidc: None,
        }
    }

    #[test]
    fn next_must_be_a_same_origin_path() {
        assert_eq!(safe_next(Some("/enroll/abc?x=1")), "/enroll/abc?x=1");
        for next in [
            None,
            Some(""),
            Some("https://evil.example/"),
            Some("//evil.example/"),
            Some("/\\evil.example/"),
            Some("/\\/evil.example/"),
            Some("\\\\evil.example"),
            Some("/\t/evil.example"),
            Some("/\n/evil.example"),
            Some("javascript:alert(1)"),
        ] {
            assert_eq!(safe_next(next), "/", "{next:?}");
        }
    }

    #[tokio::test]
    async fn state_must_be_signed_by_this_server_and_unexpired() {
        let state = api_state(1).await;
        let future = state.now().unix_timestamp() + 60;
        let signed = sign_state(&state, &sso_state(future)).unwrap();
        assert_eq!(verify_state(&state, &signed).unwrap().nonce, "nonce");

        let other_server = api_state(2).await;
        assert!(verify_state(&other_server, &signed).is_none());

        let (payload, mac) = signed.split_once('.').unwrap();
        let mut tampered: SsoState =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        tampered.next = "/elsewhere".to_owned();
        let forged = format!(
            "{}.{mac}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&tampered).unwrap())
        );
        assert!(verify_state(&state, &forged).is_none());
        assert!(verify_state(&state, payload).is_none());
        assert!(verify_state(&state, "").is_none());

        let expired = sign_state(&state, &sso_state(state.now().unix_timestamp() - 1)).unwrap();
        assert!(verify_state(&state, &expired).is_none());
    }

    #[test]
    fn allowed_domains_match_whole_domains_case_insensitively() {
        let restricted = provider(&[" Example.COM ", ""]);
        assert_eq!(restricted.allowed_domains, vec!["example.com".to_owned()]);
        assert!(domain_matches(
            &restricted,
            &Email::parse("a@EXAMPLE.com").unwrap()
        ));
        for email in [
            "a@sub.example.com",
            "a@example.com.evil",
            "a@notexample.com",
        ] {
            assert!(
                !domain_matches(&restricted, &Email::parse(email).unwrap()),
                "{email}"
            );
        }
        assert!(domain_matches(
            &provider(&[]),
            &Email::parse("a@any.example").unwrap()
        ));
    }

    #[tokio::test]
    async fn error_page_escapes_the_message() {
        let response = error_page("<script>alert('x')</script>");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(!body.contains("<script>"), "{body}");
        assert!(body.contains("&lt;script&gt;"), "{body}");
    }
}
