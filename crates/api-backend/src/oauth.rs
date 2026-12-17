//! OAuth 2.1 authorization server protocol, clients, CIMD and DCR.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api::{
    ALL_SCOPES, GET_OAUTH_AUTHORIZATION_SERVER_METADATA, GET_OAUTH_AUTHORIZE,
    GET_OAUTH_PROTECTED_RESOURCE_METADATA, OAuth, OAuthAuthorizeQuery,
    POST_OAUTH_DEVICE_AUTHORIZATION, POST_OAUTH_REGISTER, POST_OAUTH_REVOKE, POST_OAUTH_TOKEN,
};
use mttx_depot::{NewSession, NextSessionTokens, RefreshProof, SessionRefresh};
use mttx_domain::{
    NewOAuthClient, NewOAuthRequest, OAuthClientRecord, OAuthClientSource, OAuthRequestStatus,
    SessionId, SessionKind, SessionPrincipal, Timestamp, TokenId,
};
use rand::RngCore;
use rand::rngs::OsRng;
use ruse::{Body, Group, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::auth::PublicLayer;
use crate::crypto::{self, TokenPrefix};
use crate::state::{ApiState, RATE_WINDOW};

const CLIENT_WEB: &str = "mttx-web";
const CLIENT_CLI: &str = "mttx-cli";
const CLIENT_DESKTOP: &str = "mttx-desktop";
const CIMD_CACHE_TTL: Duration = Duration::from_secs(300);
const CIMD_TIMEOUT: Duration = Duration::from_secs(5);
const CIMD_MAX_BYTES: usize = 64 * 1024;
const DCR_MAX_CLIENTS: u64 = 1000;
const AUTHORIZE_REQUEST_TTL_MINUTES: i64 = 10;
const DEVICE_CODE_TTL_MINUTES: i64 = 10;
const DEVICE_POLL_INTERVAL: i64 = 5;
const ACCESS_TOKEN_MINUTES: i64 = 15;
const SESSION_DAYS: i64 = 30;

/// In-memory CIMD cache and HTTP clients with SSRF-protected DNS resolution.
pub struct OAuthService {
    pub(crate) public_client: reqwest::Client,
    pub(crate) cache: Mutex<HashMap<String, (Instant, ClientInfo)>>,
    pub(crate) passkey_challenges: Mutex<HashMap<String, (Instant, PasskeyChallenge)>>,
    pub(crate) sso_replays: Mutex<HashMap<String, Instant>>,
}

pub(crate) enum PasskeyChallenge {
    Register {
        email: mttx_domain::Email,
        state: passkey_auth::RegistrationState,
    },
    Login {
        email: mttx_domain::Email,
        state: passkey_auth::AuthenticationState,
    },
}

impl OAuthService {
    pub fn from_env() -> Self {
        let allow_private = std::env::var("MATTRAX_ALLOW_PRIVATE_CIMD")
            .ok()
            .map(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes"
                )
            })
            .unwrap_or(false);
        Self::new(allow_private)
    }

    pub fn new(allow_private: bool) -> Self {
        Self {
            public_client: build_client(allow_private),
            cache: Mutex::new(HashMap::new()),
            passkey_challenges: Mutex::new(HashMap::new()),
            sso_replays: Mutex::new(HashMap::new()),
        }
    }
}

fn build_client(allow_private: bool) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(CIMD_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(SafeResolver { allow_private }))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

struct SafeResolver {
    allow_private: bool,
}

impl reqwest::dns::Resolve for SafeResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        let allow_private = self.allow_private;
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })?;
            let filtered: Vec<SocketAddr> = addrs
                .filter(|addr| allow_private || is_public_ip(addr.ip()))
                .collect();
            if filtered.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "no public address for host",
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(filtered.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || ip.is_unspecified()
        || octets[0] == 0
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        || octets[0] >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_multicast() || ip.is_unspecified() {
        return false;
    }
    let segments = ip.segments();
    if (segments[0] & 0xfe00) == 0xfc00 || (segments[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    true
}

impl std::fmt::Debug for OAuthService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthService").finish_non_exhaustive()
    }
}

/// JSON snapshot of the client metadata used for consent and tracing.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClientSnapshot {
    pub client_id: String,
    pub client_name: String,
    #[serde(default)]
    pub logo_uri: Option<String>,
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub is_builtin: bool,
}

#[derive(Clone, Debug)]
pub struct ClientInfo {
    pub client_id: String,
    pub source: OAuthClientSource,
    pub client_name: String,
    pub logo_uri: Option<String>,
    pub redirect_uris: Vec<String>,
    pub native_loopback: bool,
    pub is_builtin: bool,
}

impl ClientInfo {
    fn snapshot(&self) -> String {
        serde_json::to_string(&ClientSnapshot {
            client_id: self.client_id.clone(),
            client_name: self.client_name.clone(),
            logo_uri: self.logo_uri.clone(),
            redirect_uris: self.redirect_uris.clone(),
            is_builtin: self.is_builtin,
        })
        .unwrap_or_else(|_| "{}".to_owned())
    }
}

fn builtin_client(client_id: &str, base_url: &str) -> Option<ClientInfo> {
    match client_id {
        CLIENT_CLI => Some(ClientInfo {
            client_id: CLIENT_CLI.to_owned(),
            source: OAuthClientSource::BuiltIn,
            client_name: "Mattrax CLI".to_owned(),
            logo_uri: None,
            redirect_uris: Vec::new(),
            native_loopback: true,
            is_builtin: true,
        }),
        CLIENT_DESKTOP => Some(ClientInfo {
            client_id: CLIENT_DESKTOP.to_owned(),
            source: OAuthClientSource::BuiltIn,
            client_name: "Mattrax Desktop".to_owned(),
            logo_uri: None,
            redirect_uris: Vec::new(),
            native_loopback: true,
            is_builtin: true,
        }),
        CLIENT_WEB => Some(ClientInfo {
            client_id: CLIENT_WEB.to_owned(),
            source: OAuthClientSource::BuiltIn,
            client_name: "Mattrax Web".to_owned(),
            logo_uri: None,
            redirect_uris: vec![format!("{}/oauth/callback", base_url.trim_end_matches('/'))],
            native_loopback: false,
            is_builtin: true,
        }),
        _ => None,
    }
}

fn loopback_uri_parts(uri: &str) -> Option<(&'static str, u16, String)> {
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = match url.host_str()? {
        "127.0.0.1" => "127.0.0.1",
        "[::1]" | "::1" => "[::1]",
        _ => return None,
    };
    let port = url.port()?;
    if port == 0 {
        return None;
    }
    let mut path = url.path().to_owned();
    if let Some(query) = url.query() {
        path.push('?');
        path.push_str(query);
    }
    Some((host, port, path))
}

fn loopback_redirect_matches(registered: &str, requested: &str) -> bool {
    let Some((rhost, _, rpath)) = loopback_uri_parts(registered) else {
        return false;
    };
    let Some((qhost, _, qpath)) = loopback_uri_parts(requested) else {
        return false;
    };
    rhost == qhost && rpath == qpath
}

fn redirect_uri_matches(client: &ClientInfo, redirect_uri: &str) -> bool {
    if client.native_loopback {
        return loopback_uri_parts(redirect_uri).is_some_and(|(_, _, path)| path == "/callback");
    }
    client.redirect_uris.iter().any(|registered| {
        registered == redirect_uri || loopback_redirect_matches(registered, redirect_uri)
    })
}

fn validate_redirect_uri(value: &str) -> Result<(), String> {
    if value.len() > 2048 {
        return Err("redirect_uri is too long".to_owned());
    }
    let url = Url::parse(value).map_err(|_| "redirect_uri is not a valid URL".to_owned())?;
    if url.fragment().is_some() {
        return Err("redirect_uri must not contain a fragment".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("redirect_uri must not contain userinfo".to_owned());
    }
    match url.scheme() {
        "https" => {
            url.host_str()
                .ok_or_else(|| "redirect_uri needs a host".to_owned())?;
        }
        "http" => {
            let Some(host) = url.host_str() else {
                return Err("redirect_uri needs a host".to_owned());
            };
            if !matches!(host, "127.0.0.1" | "[::1]" | "::1" | "localhost") {
                return Err("http redirect_uri must use loopback".to_owned());
            }
        }
        scheme => {
            if scheme.len() > 64
                || !scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-' | '_'))
            {
                return Err("redirect_uri has an invalid scheme".to_owned());
            }
            if url.host_str().is_none() && url.path().is_empty() {
                return Err("native redirect_uri needs a target".to_owned());
            }
        }
    }
    Ok(())
}

fn validate_client_id_cimd(client_id: &str) -> Result<Url, String> {
    let url = Url::parse(client_id).map_err(|_| "client_id is not a URL".to_owned())?;
    if url.scheme() != "https" {
        return Err("CIMD client_id must use https".to_owned());
    }
    if url.host_str().is_none() {
        return Err("CIMD client_id needs a host".to_owned());
    }
    if url.path().is_empty() || url.path() == "/" {
        return Err("CIMD client_id must have a path".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("CIMD client_id must not contain userinfo".to_owned());
    }
    if url.fragment().is_some() {
        return Err("CIMD client_id must not contain a fragment".to_owned());
    }
    Ok(url)
}

async fn resolve_client(state: &ApiState, client_id: &str) -> Result<ClientInfo, String> {
    let base_url = state
        .public_url
        .clone()
        .unwrap_or_else(|| "http://localhost:9005".to_owned());
    if let Some(client) = builtin_client(client_id, &base_url) {
        return Ok(client);
    }
    if client_id.starts_with("https://") {
        return fetch_cimd(state, client_id).await;
    }
    if let Some(record) = state
        .depot
        .oauth_client_get(client_id)
        .await
        .map_err(|error| error.to_string())?
    {
        return client_from_record(&record);
    }
    Err("unknown client_id".to_owned())
}

fn client_from_record(record: &OAuthClientRecord) -> Result<ClientInfo, String> {
    #[derive(Deserialize)]
    struct Metadata {
        #[serde(default)]
        client_name: Option<String>,
        #[serde(default)]
        logo_uri: Option<String>,
    }
    let metadata: Metadata = serde_json::from_str(&record.metadata).map_err(|e| e.to_string())?;
    let redirect_uris: Vec<String> =
        serde_json::from_str(&record.redirect_uris).map_err(|e| e.to_string())?;
    Ok(ClientInfo {
        client_id: record.client_id.clone(),
        source: OAuthClientSource::Dcr,
        client_name: metadata
            .client_name
            .unwrap_or_else(|| "OAuth client".to_owned()),
        logo_uri: metadata.logo_uri,
        redirect_uris,
        native_loopback: false,
        is_builtin: false,
    })
}

async fn fetch_cimd(state: &ApiState, client_id: &str) -> Result<ClientInfo, String> {
    let url = validate_client_id_cimd(client_id)?;
    {
        let cache = state
            .oauth
            .cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some((stored_at, info)) = cache.get(client_id)
            && stored_at.elapsed() < CIMD_CACHE_TTL
        {
            return Ok(info.clone());
        }
    }
    let mut response = state
        .oauth
        .public_client
        .get(url.as_str())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| "could not fetch client metadata".to_owned())?;
    if !response.status().is_success() {
        return Err("client metadata endpoint returned an error".to_owned());
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !content_type
        .split(';')
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err("client metadata must be application/json".to_owned());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "could not read client metadata".to_owned())?
    {
        if bytes.len() + chunk.len() > CIMD_MAX_BYTES {
            return Err("client metadata document is too large".to_owned());
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "client metadata is not JSON".to_owned())?;
    let metadata_client_id = value
        .get("client_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "client metadata is missing client_id".to_owned())?;
    if metadata_client_id != client_id {
        return Err("client metadata client_id does not match its URL".to_owned());
    }
    let redirect_uris_value = value
        .get("redirect_uris")
        .and_then(Value::as_array)
        .ok_or_else(|| "client metadata is missing redirect_uris".to_owned())?;
    if redirect_uris_value.is_empty() || redirect_uris_value.len() > 20 {
        return Err("client metadata redirect_uris is invalid".to_owned());
    }
    let mut redirect_uris = Vec::new();
    for entry in redirect_uris_value {
        let uri = entry
            .as_str()
            .ok_or_else(|| "redirect_uris must be strings".to_owned())?;
        validate_redirect_uri(uri)?;
        redirect_uris.push(uri.to_owned());
    }
    if let Some(method) = value
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str)
        && method != "none"
    {
        return Err("only public clients are supported".to_owned());
    }
    if let Some(grants) = value.get("grant_types").and_then(Value::as_array) {
        for grant in grants {
            let Some(grant) = grant.as_str() else {
                return Err("grant_types must be strings".to_owned());
            };
            if !matches!(
                grant,
                "authorization_code"
                    | "refresh_token"
                    | "urn:ietf:params:oauth:grant-type:device_code"
            ) {
                return Err("unsupported grant type".to_owned());
            }
        }
    }
    if let Some(responses) = value.get("response_types").and_then(Value::as_array) {
        for response_type in responses {
            if response_type.as_str() != Some("code") {
                return Err("only the authorization code response type is supported".to_owned());
            }
        }
    }
    let client_name = value
        .get("client_name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.chars().take(120).collect::<String>())
        .unwrap_or_else(|| url.host_str().unwrap_or("OAuth client").to_owned());
    let logo_uri = value
        .get("logo_uri")
        .and_then(Value::as_str)
        .and_then(|uri| {
            let parsed = Url::parse(uri).ok()?;
            matches!(parsed.scheme(), "https" | "http").then(|| uri.to_owned())
        });
    let info = ClientInfo {
        client_id: client_id.to_owned(),
        source: OAuthClientSource::Cimd,
        client_name,
        logo_uri,
        redirect_uris,
        native_loopback: false,
        is_builtin: false,
    };
    let mut cache = state
        .oauth
        .cache
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    cache.insert(client_id.to_owned(), (Instant::now(), info.clone()));
    Ok(info)
}

pub(crate) fn parse_form(body: &[u8]) -> Result<HashMap<String, String>, String> {
    let text = std::str::from_utf8(body).map_err(|_| "form body is not UTF-8".to_owned())?;
    if text.len() > 128 * 1024 {
        return Err("form body is too large".to_owned());
    }
    let mut map = HashMap::new();
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(form_decode(key)?, form_decode(value)?);
    }
    Ok(map)
}

fn form_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err("invalid percent encoding".to_owned());
                }
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .map_err(|_| "invalid percent encoding".to_owned())?;
                out.push(
                    u8::from_str_radix(hex, 16)
                        .map_err(|_| "invalid percent encoding".to_owned())?,
                );
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "form value is not UTF-8".to_owned())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn append_query(url: &str, params: &[(&str, &str)]) -> String {
    let mut out = url.to_owned();
    let mut first = !url.contains('?');
    for (key, value) in params {
        out.push(if first { '?' } else { '&' });
        first = false;
        out.push_str(&percent_encode(key));
        out.push('=');
        out.push_str(&percent_encode(value));
    }
    out
}

fn json_response(status: StatusCode, value: &Value) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .header(http::header::CACHE_CONTROL, "no-store")
        .header(http::header::PRAGMA, "no-cache")
        .body(Body::from(body))
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn oauth_error(status: StatusCode, error: &str, description: &str) -> http::Response<Body> {
    json_response(
        status,
        &json!({"error": error, "error_description": description}),
    )
}

fn redirect_response(location: &str) -> http::Response<Body> {
    http::Response::builder()
        .status(StatusCode::FOUND)
        .header(http::header::LOCATION, location)
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn normalize_scopes(scope: &str) -> Result<Vec<String>, String> {
    let mut scopes = Vec::new();
    for item in scope.split_whitespace() {
        if !ALL_SCOPES.iter().any(|candidate| candidate.name == item) {
            return Err(format!("unknown scope '{item}'"));
        }
        if !scopes.iter().any(|existing: &String| existing == item) {
            scopes.push(item.to_owned());
        }
    }
    Ok(scopes)
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn valid_pkce_challenge(value: &str) -> bool {
    value.len() >= 43
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

fn issue_user_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|byte| ALPHABET[usize::from(*byte) % ALPHABET.len()] as char)
        .collect()
}

pub fn normalize_user_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn display_user_code(normalized: &str) -> String {
    if normalized.len() == 8 {
        format!("{}-{}", &normalized[..4], &normalized[4..])
    } else {
        normalized.to_owned()
    }
}

fn token_payload(access_token: String, refresh_token: Option<String>, scopes: &[String]) -> Value {
    let mut value = json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": ACCESS_TOKEN_MINUTES * 60,
        "scope": scopes.join(" "),
    });
    if let Some(refresh) = refresh_token {
        value["refresh_token"] = Value::String(refresh);
    }
    value
}

pub(crate) struct IssuedTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub session_id: SessionId,
}

pub(crate) async fn issue_cli_grant(
    state: &ApiState,
    email: &mttx_domain::Email,
) -> Result<IssuedTokens, String> {
    let base_url = state
        .public_url
        .clone()
        .unwrap_or_else(|| "http://localhost:9005".to_owned());
    let client =
        builtin_client(CLIENT_CLI, &base_url).ok_or_else(|| "missing CLI client".to_owned())?;
    let scopes: Vec<String> = ALL_SCOPES
        .iter()
        .map(|scope| scope.name.to_owned())
        .collect();
    create_oauth_session(state, email, &client, &scopes, None).await
}

pub(crate) async fn create_oauth_session(
    state: &ApiState,
    email: &mttx_domain::Email,
    client: &ClientInfo,
    scopes: &[String],
    idp: Option<String>,
) -> Result<IssuedTokens, String> {
    let now = Timestamp::now();
    let session_id = SessionId::generate();
    let access_id = TokenId::generate();
    let access_secret = crypto::generate_secret();
    let access_token = crypto::format_token(TokenPrefix::Access, &access_id, &access_secret);
    let access_expires_at = now.add_minutes(ACCESS_TOKEN_MINUTES);
    let session_expires_at = now.add_days(SESSION_DAYS);
    let offline = scopes.iter().any(|scope| scope == "offline_access");
    let (refresh_id, refresh_secret, refresh_token) = if offline {
        let id = TokenId::generate();
        let secret = crypto::generate_secret();
        let token = crypto::format_token(TokenPrefix::Refresh, &id, &secret);
        (Some(id), Some(secret), Some(token))
    } else {
        (None, None, None)
    };
    state
        .depot
        .session_create(NewSession {
            email: email.clone(),
            session_id: session_id.clone(),
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: client.client_id.clone(),
            client_source: client.source,
            client_snapshot: Some(client.snapshot()),
            scopes: scopes.join(" "),
            idp,
            refresh_id: refresh_id.clone(),
            refresh_secret_sha256: refresh_secret
                .as_ref()
                .map(|secret| crypto::hash_secret(secret)),
            access_id: Some(access_id),
            access_secret_sha256: Some(crypto::hash_secret(&access_secret)),
            created_at: now,
            session_expires_at,
            access_expires_at: Some(access_expires_at),
        })
        .await
        .map_err(|error| error.to_string())?;
    Ok(IssuedTokens {
        access_token,
        refresh_token,
        session_id,
    })
}

pub fn oauth(state: Arc<ApiState>) -> Group<OAuth> {
    Group::<OAuth>::new()
        .annotate(OpenAPI::Description(
            "OAuth 2.1 authorization server endpoints.",
        ))
        .with(authorization_server_metadata(Arc::clone(&state)))
        .with(protected_resource_metadata(Arc::clone(&state)))
        .with(authorize(Arc::clone(&state)))
        .with(token(Arc::clone(&state)))
        .with(revoke(Arc::clone(&state)))
        .with(device_authorization(Arc::clone(&state)))
        .with(register(state))
}

fn authorization_server_metadata(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    GET_OAUTH_AUTHORIZATION_SERVER_METADATA.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let base = state.base_url(&req.raw().headers);
            let base = base.trim_end_matches('/').to_owned();
            let value = json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/oauth/authorize"),
                "token_endpoint": format!("{base}/oauth/token"),
                "revocation_endpoint": format!("{base}/oauth/revoke"),
                "device_authorization_endpoint": format!("{base}/oauth/device_authorization"),
                "registration_endpoint": format!("{base}/oauth/register"),
                "response_types_supported": ["code"],
                "grant_types_supported": [
                    "authorization_code",
                    "refresh_token",
                    "urn:ietf:params:oauth:grant-type:device_code"
                ],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["none"],
                "revocation_endpoint_auth_methods_supported": ["none"],
                "scopes_supported": ALL_SCOPES.iter().map(|scope| scope.name).collect::<Vec<_>>(),
                "client_id_metadata_document_supported": true,
                "response_modes_supported": ["query"],
            });
            Ok(Responses::raw(json_response(StatusCode::OK, &value)))
        }
    })
}

fn protected_resource_metadata(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    GET_OAUTH_PROTECTED_RESOURCE_METADATA.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let base = state.base_url(&req.raw().headers);
            let base = base.trim_end_matches('/').to_owned();
            let value = json!({
                "resource": format!("{base}/api/v1"),
                "authorization_servers": [base],
                "bearer_methods_supported": ["header"],
                "scopes_supported": ALL_SCOPES.iter().map(|scope| scope.name).collect::<Vec<_>>(),
            });
            Ok(Responses::raw(json_response(StatusCode::OK, &value)))
        }
    })
}

fn invalid_redirect() -> http::Response<Body> {
    oauth_error(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        "invalid client or redirect_uri",
    )
}

fn authorize_error_redirect(
    redirect_uri: &str,
    error: &str,
    description: &str,
    state_param: Option<&str>,
    iss: &str,
) -> http::Response<Body> {
    let mut params = vec![
        ("error", error),
        ("error_description", description),
        ("iss", iss),
    ];
    if let Some(state) = state_param {
        params.push(("state", state));
    }
    redirect_response(&append_query(redirect_uri, &params))
}

fn authorize(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    GET_OAUTH_AUTHORIZE.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let query: &OAuthAuthorizeQuery = &req.query;
            let base = state.base_url(&req.raw().headers);
            let iss = base.trim_end_matches('/').to_owned();
            let Some(client_id) = query.client_id.as_deref().filter(|value| !value.is_empty())
            else {
                return Ok(Responses::raw(invalid_redirect()));
            };
            let client = match resolve_client(&state, client_id).await {
                Ok(client) => client,
                Err(message) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_client",
                        &message,
                    )));
                }
            };
            let Some(redirect_uri) = query
                .redirect_uri
                .as_deref()
                .filter(|value| !value.is_empty())
            else {
                return Ok(Responses::raw(invalid_redirect()));
            };
            if !redirect_uri_matches(&client, redirect_uri) {
                return Ok(Responses::raw(invalid_redirect()));
            }
            let state_param = query.state.as_deref();
            if query.response_type.as_deref() != Some("code") {
                return Ok(Responses::raw(authorize_error_redirect(
                    redirect_uri,
                    "unsupported_response_type",
                    "only response_type=code is supported",
                    state_param,
                    &iss,
                )));
            }
            let code_challenge = query.code_challenge.as_deref().unwrap_or("");
            if query.code_challenge_method.as_deref() != Some("S256") {
                return Ok(Responses::raw(authorize_error_redirect(
                    redirect_uri,
                    "invalid_request",
                    "code_challenge_method must be S256",
                    state_param,
                    &iss,
                )));
            }
            if !valid_pkce_challenge(code_challenge) {
                return Ok(Responses::raw(authorize_error_redirect(
                    redirect_uri,
                    "invalid_request",
                    "code_challenge is missing or malformed",
                    state_param,
                    &iss,
                )));
            }
            let scopes = match normalize_scopes(query.scope.as_deref().unwrap_or("")) {
                Ok(scopes) => scopes,
                Err(message) => {
                    return Ok(Responses::raw(authorize_error_redirect(
                        redirect_uri,
                        "invalid_scope",
                        &message,
                        state_param,
                        &iss,
                    )));
                }
            };
            if let Some(prompt) = query.prompt.as_deref()
                && !matches!(prompt, "none" | "login" | "consent" | "select_account")
            {
                return Ok(Responses::raw(authorize_error_redirect(
                    redirect_uri,
                    "invalid_request",
                    "unsupported prompt value",
                    state_param,
                    &iss,
                )));
            }
            let now = Timestamp::now();
            let request_id = format!("oar_{}", ulid::Ulid::new());
            if let Err(error) = state
                .depot
                .oauth_request_create(NewOAuthRequest {
                    id: request_id.clone(),
                    client_id: client.client_id.clone(),
                    client_source: client.source,
                    client_snapshot: client.snapshot(),
                    redirect_uri: Some(redirect_uri.to_owned()),
                    scopes: scopes.join(" "),
                    pkce_challenge: Some(code_challenge.to_owned()),
                    state: state_param.map(str::to_owned),
                    device_code_hash: None,
                    user_code: None,
                    poll_interval: None,
                    expires_at: now.add_minutes(AUTHORIZE_REQUEST_TTL_MINUTES),
                    created_at: now,
                })
                .await
            {
                return Ok(Responses::raw(oauth_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "server_error",
                    &error.to_string(),
                )));
            }
            let mut target = format!("/consent?request={}", percent_encode(&request_id));
            if let Some(hint) = query
                .login_hint
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                target = append_query(&target, &[("login_hint", hint)]);
            }
            Ok(Responses::raw(redirect_response(&target)))
        }
    })
}

fn token(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    POST_OAUTH_TOKEN.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "could not read request body",
                    )));
                }
            };
            let form = match parse_form(&bytes) {
                Ok(form) => form,
                Err(message) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        &message,
                    )));
                }
            };
            let response = match form.get("grant_type").map(String::as_str) {
                Some("authorization_code") => exchange_authorization_code(&state, &form).await,
                Some("refresh_token") => exchange_refresh_token(&state, &form).await,
                Some("urn:ietf:params:oauth:grant-type:device_code") => {
                    exchange_device_code(&state, &form).await
                }
                Some(_) => oauth_error(
                    StatusCode::BAD_REQUEST,
                    "unsupported_grant_type",
                    "this grant type is not supported",
                ),
                None => oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "grant_type is required",
                ),
            };
            Ok(Responses::raw(response))
        }
    })
}

async fn exchange_authorization_code(
    state: &ApiState,
    form: &HashMap<String, String>,
) -> http::Response<Body> {
    let Some(code) = form.get("code") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "code is required",
        );
    };
    let Some(client_id) = form.get("client_id").filter(|value| !value.is_empty()) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "client_id is required",
        );
    };
    let Some(redirect_uri) = form.get("redirect_uri") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "redirect_uri is required",
        );
    };
    let Some(verifier) = form.get("code_verifier") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "code_verifier is required",
        );
    };
    let hash = crypto::hash_secret(code);
    let Some(request) = state
        .depot
        .oauth_request_find_by_code_hash(&hash)
        .await
        .ok()
        .flatten()
    else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid authorization code",
        );
    };
    if request.status == OAuthRequestStatus::Consumed {
        if let Some(session_id) = request.issued_session_id.clone() {
            let _ = state
                .depot
                .session_revoke_by_id(&session_id, Timestamp::now())
                .await;
        }
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "authorization code was already used",
        );
    }
    if request.status != OAuthRequestStatus::CodeIssued {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "authorization code is not valid",
        );
    }
    let now = Timestamp::now();
    if request.code_expires_at.is_none_or(|expires| expires <= now) || request.expires_at <= now {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "authorization code has expired",
        );
    }
    if request.client_id != *client_id
        || request.redirect_uri.as_deref() != Some(redirect_uri.as_str())
    {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "grant does not match the request",
        );
    }
    if request.pkce_challenge.as_deref() != Some(pkce_challenge(verifier).as_str()) {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "PKCE verification failed",
        );
    }
    let Some(email) = request.approved_by.clone() else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "request was not approved",
        );
    };
    let Ok(client) = resolve_client(state, &request.client_id).await else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client",
            "client no longer exists",
        );
    };
    let scopes = request.scope_list();
    let idp = match request.session_id.as_ref() {
        Some(session_id) => state
            .depot
            .session_get(session_id)
            .await
            .ok()
            .flatten()
            .and_then(|session| session.idp),
        None => None,
    };
    let issued = match create_oauth_session(state, &email, &client, &scopes, idp).await {
        Ok(issued) => issued,
        Err(message) => {
            return oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", &message);
        }
    };
    match state
        .depot
        .oauth_request_consume(&request.id, &issued.session_id, now)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => {
            let _ = state
                .depot
                .session_revoke_by_id(&issued.session_id, now)
                .await;
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_grant",
                "authorization code was already used",
            );
        }
        Err(error) => {
            let _ = state
                .depot
                .session_revoke_by_id(&issued.session_id, now)
                .await;
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                &error.to_string(),
            );
        }
    }
    json_response(
        StatusCode::OK,
        &token_payload(issued.access_token, issued.refresh_token, &scopes),
    )
}

async fn exchange_refresh_token(
    state: &ApiState,
    form: &HashMap<String, String>,
) -> http::Response<Body> {
    let Some(refresh_token) = form.get("refresh_token") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "refresh_token is required",
        );
    };
    let Some(parsed) = crypto::parse_token(refresh_token) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid refresh token",
        );
    };
    if parsed.kind != TokenPrefix::Refresh {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid refresh token",
        );
    }
    let secret_hash = crypto::hash_secret(&parsed.secret);
    let session = state
        .depot
        .refresh_token_session(&parsed.id, &secret_hash)
        .await
        .ok()
        .flatten();
    let Some(session) = session else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid refresh token",
        );
    };
    if let Some(client_id) = form.get("client_id").filter(|value| !value.is_empty())
        && session.client_id != *client_id
    {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "refresh token does not belong to this client",
        );
    }
    let now = Timestamp::now();
    let next_refresh_id = TokenId::generate();
    let next_access_id = TokenId::generate();
    let next_refresh_secret = crypto::generate_secret();
    let next_access_secret = crypto::generate_secret();
    let next_refresh_token =
        crypto::format_token(TokenPrefix::Refresh, &next_refresh_id, &next_refresh_secret);
    let next_access_token =
        crypto::format_token(TokenPrefix::Access, &next_access_id, &next_access_secret);
    let access_expires_at = now.add_minutes(ACCESS_TOKEN_MINUTES);
    let refresh_expires_at = session.expires_at;
    match state
        .depot
        .session_refresh(
            RefreshProof {
                refresh_id: parsed.id,
                secret_sha256: secret_hash,
                now,
            },
            NextSessionTokens {
                next_refresh_id,
                next_refresh_secret_sha256: crypto::hash_secret(&next_refresh_secret),
                next_refresh_expires_at: refresh_expires_at,
                next_access_id,
                next_access_secret_sha256: crypto::hash_secret(&next_access_secret),
                next_access_expires_at: access_expires_at,
                now,
            },
        )
        .await
    {
        Ok(SessionRefresh::Rotated { .. }) => {
            let scopes = session.scope_list();
            json_response(
                StatusCode::OK,
                &token_payload(next_access_token, Some(next_refresh_token), &scopes),
            )
        }
        Ok(SessionRefresh::Reused) => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "refresh token was already used; sign in again",
        ),
        Ok(SessionRefresh::Invalid) | Err(_) => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid refresh token",
        ),
    }
}

async fn exchange_device_code(
    state: &ApiState,
    form: &HashMap<String, String>,
) -> http::Response<Body> {
    let Some(device_code) = form.get("device_code") else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "device_code is required",
        );
    };
    let Some(client_id) = form.get("client_id").filter(|value| !value.is_empty()) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "client_id is required",
        );
    };
    let hash = crypto::hash_secret(device_code);
    let Some(request) = state
        .depot
        .oauth_request_find_by_device_code_hash(&hash)
        .await
        .ok()
        .flatten()
    else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid device code",
        );
    };
    let now = Timestamp::now();
    if request.expires_at <= now {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "expired_token",
            "the device code has expired",
        );
    }
    if request.client_id != *client_id {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "device code does not belong to this client",
        );
    }
    match request.status {
        OAuthRequestStatus::Pending => {
            let interval = request.poll_interval.unwrap_or(DEVICE_POLL_INTERVAL).max(1);
            if let Some(last) = request.last_polled_at
                && now < last.add_seconds(interval)
            {
                let _ = state.depot.oauth_request_touch_poll(&request.id, now).await;
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "slow_down",
                    "polling too frequently",
                );
            }
            let _ = state.depot.oauth_request_touch_poll(&request.id, now).await;
            oauth_error(
                StatusCode::BAD_REQUEST,
                "authorization_pending",
                "the user has not approved this device yet",
            )
        }
        OAuthRequestStatus::Denied => oauth_error(
            StatusCode::BAD_REQUEST,
            "access_denied",
            "the user denied the request",
        ),
        OAuthRequestStatus::Consumed => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "device code was already used",
        ),
        OAuthRequestStatus::CodeIssued => oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "invalid device code state",
        ),
        OAuthRequestStatus::Approved => {
            let Some(email) = request.approved_by.clone() else {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    "device was not approved",
                );
            };
            let Ok(client) = resolve_client(state, &request.client_id).await else {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_client",
                    "client no longer exists",
                );
            };
            let scopes = request.scope_list();
            let idp = match request.session_id.as_ref() {
                Some(session_id) => state
                    .depot
                    .session_get(session_id)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|session| session.idp),
                None => None,
            };
            let issued = match create_oauth_session(state, &email, &client, &scopes, idp).await {
                Ok(issued) => issued,
                Err(message) => {
                    return oauth_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        &message,
                    );
                }
            };
            match state
                .depot
                .oauth_request_consume(&request.id, &issued.session_id, now)
                .await
            {
                Ok(Some(_)) => json_response(
                    StatusCode::OK,
                    &token_payload(issued.access_token, issued.refresh_token, &scopes),
                ),
                Ok(None) => {
                    let _ = state
                        .depot
                        .session_revoke_by_id(&issued.session_id, now)
                        .await;
                    oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_grant",
                        "device code was already used",
                    )
                }
                Err(error) => {
                    let _ = state
                        .depot
                        .session_revoke_by_id(&issued.session_id, now)
                        .await;
                    oauth_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        &error.to_string(),
                    )
                }
            }
        }
    }
}

fn revoke(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    POST_OAUTH_REVOKE.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "could not read request body",
                    )));
                }
            };
            let form = match parse_form(&bytes) {
                Ok(form) => form,
                Err(message) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        &message,
                    )));
                }
            };
            let response = revoke_token(&state, &form).await;
            Ok(Responses::raw(response))
        }
    })
}

async fn revoke_token(state: &ApiState, form: &HashMap<String, String>) -> http::Response<Body> {
    let Some(token) = form.get("token").filter(|value| !value.is_empty()) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "token is required",
        );
    };
    let Some(parsed) = crypto::parse_token(token) else {
        return empty_no_store();
    };
    let secret_hash = crypto::hash_secret(&parsed.secret);
    let session = match parsed.kind {
        TokenPrefix::Access => state
            .depot
            .access_token_session(&parsed.id, &secret_hash)
            .await
            .ok()
            .flatten(),
        TokenPrefix::Refresh => state
            .depot
            .refresh_token_session(&parsed.id, &secret_hash)
            .await
            .ok()
            .flatten(),
        TokenPrefix::Personal => None,
    };
    let Some(session) = session else {
        return empty_no_store();
    };
    if let Some(client_id) = form.get("client_id").filter(|value| !value.is_empty())
        && session.client_id != *client_id
    {
        return empty_no_store();
    }
    let _ = state
        .depot
        .session_revoke_by_id(&session.id, Timestamp::now())
        .await;
    empty_no_store()
}

fn empty_no_store() -> http::Response<Body> {
    http::Response::builder()
        .status(StatusCode::OK)
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn device_authorization(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    POST_OAUTH_DEVICE_AUTHORIZATION.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "could not read request body",
                    )));
                }
            };
            let form = match parse_form(&bytes) {
                Ok(form) => form,
                Err(message) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        &message,
                    )));
                }
            };
            let Some(client_id) = form.get("client_id").filter(|value| !value.is_empty()) else {
                return Ok(Responses::raw(oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "client_id is required",
                )));
            };
            let client = match resolve_client(&state, client_id).await {
                Ok(client) => client,
                Err(message) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_client",
                        &message,
                    )));
                }
            };
            let scopes = match normalize_scopes(form.get("scope").map(String::as_str).unwrap_or(""))
            {
                Ok(scopes) => scopes,
                Err(message) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_scope",
                        &message,
                    )));
                }
            };
            let now = Timestamp::now();
            let device_code = crypto::generate_secret();
            let device_hash = crypto::hash_secret(&device_code);
            let user_code = issue_user_code();
            let request_id = format!("oar_{}", ulid::Ulid::new());
            if let Err(error) = state
                .depot
                .oauth_request_create(NewOAuthRequest {
                    id: request_id,
                    client_id: client.client_id.clone(),
                    client_source: client.source,
                    client_snapshot: client.snapshot(),
                    redirect_uri: None,
                    scopes: scopes.join(" "),
                    pkce_challenge: None,
                    state: None,
                    device_code_hash: Some(device_hash),
                    user_code: Some(user_code.clone()),
                    poll_interval: Some(DEVICE_POLL_INTERVAL),
                    expires_at: now.add_minutes(DEVICE_CODE_TTL_MINUTES),
                    created_at: now,
                })
                .await
            {
                return Ok(Responses::raw(oauth_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "server_error",
                    &error.to_string(),
                )));
            }
            let base = state.base_url(&headers);
            let base = base.trim_end_matches('/').to_owned();
            let verification_uri = format!("{base}/device");
            let display = display_user_code(&user_code);
            let verification_uri_complete =
                append_query(&verification_uri, &[("user_code", &display)]);
            let value = json!({
                "device_code": device_code,
                "user_code": display,
                "verification_uri": verification_uri,
                "verification_uri_complete": verification_uri_complete,
                "expires_in": DEVICE_CODE_TTL_MINUTES * 60,
                "interval": DEVICE_POLL_INTERVAL,
            });
            Ok(Responses::raw(json_response(StatusCode::OK, &value)))
        }
    })
}

fn register(state: Arc<ApiState>) -> ruse::Handled<OAuth> {
    POST_OAUTH_REGISTER.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let ip = client_ip(&headers);
            if let Err(retry) = state
                .limits
                .check(&format!("oauth-register:{ip}"), 10, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Ok(Responses::raw(problem_response_with_retry(
                    StatusCode::TOO_MANY_REQUESTS,
                    "invalid_request",
                    "too many client registrations from this address",
                    &retry,
                )));
            }
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Ok(Responses::raw(oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_client_metadata",
                        "could not read request body",
                    )));
                }
            };
            let response = register_client(&state, &bytes, &ip).await;
            Ok(Responses::raw(response))
        }
    })
}

fn problem_response_with_retry(
    status: StatusCode,
    code: &str,
    detail: &str,
    retry: &str,
) -> http::Response<Body> {
    let body = serde_json::to_vec(&json!({
        "type": format!("about:blank#{code}"),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code,
        "detail": detail,
    }))
    .unwrap_or_default();
    http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/problem+json")
        .header(http::header::RETRY_AFTER, retry)
        .body(Body::from(body))
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn client_ip(headers: &http::HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_owned()
}

async fn register_client(state: &ApiState, body: &[u8], ip: &str) -> http::Response<Body> {
    let value: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_client_metadata",
                "request body must be JSON",
            );
        }
    };
    let Some(object) = value.as_object() else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "registration must be a JSON object",
        );
    };
    if let Some(method) = object
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str)
        && method != "none"
    {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "only public clients are supported",
        );
    }
    let Some(redirect_uris) = object.get("redirect_uris").and_then(Value::as_array) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "redirect_uris is required",
        );
    };
    if redirect_uris.is_empty() || redirect_uris.len() > 20 {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "redirect_uris must contain between 1 and 20 entries",
        );
    }
    let mut uris = Vec::new();
    for entry in redirect_uris {
        let Some(uri) = entry.as_str() else {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                "redirect_uris must be strings",
            );
        };
        if let Err(message) = validate_redirect_uri(uri) {
            return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", &message);
        }
        if !uris.iter().any(|existing: &String| existing == uri) {
            uris.push(uri.to_owned());
        }
    }
    if object.contains_key("client_secret") || object.contains_key("jwks_uri") {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "confidential clients are not supported",
        );
    }
    if let Some(grants) = object.get("grant_types").and_then(Value::as_array) {
        for grant in grants {
            let Some(grant) = grant.as_str() else {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_client_metadata",
                    "grant_types must be strings",
                );
            };
            if !matches!(
                grant,
                "authorization_code"
                    | "refresh_token"
                    | "urn:ietf:params:oauth:grant-type:device_code"
            ) {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_client_metadata",
                    "unsupported grant type",
                );
            }
        }
    }
    if let Some(responses) = object.get("response_types").and_then(Value::as_array) {
        for response_type in responses {
            if response_type.as_str() != Some("code") {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_client_metadata",
                    "only the authorization code response type is supported",
                );
            }
        }
    }
    match state.depot.oauth_client_count().await {
        Ok(count) if count >= DCR_MAX_CLIENTS => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_client_metadata",
                "the dynamic client registration limit has been reached",
            );
        }
        Err(error) => {
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                &error.to_string(),
            );
        }
        _ => {}
    }
    let client_id = format!("dcr_{}", ulid::Ulid::new().to_string().to_ascii_lowercase());
    let client_name = object
        .get("client_name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.chars().take(120).collect::<String>())
        .unwrap_or_else(|| "OAuth client".to_owned());
    let mut metadata = serde_json::Map::new();
    metadata.insert("client_id".into(), Value::String(client_id.clone()));
    metadata.insert("client_name".into(), Value::String(client_name.clone()));
    for key in [
        "client_uri",
        "logo_uri",
        "tos_uri",
        "policy_uri",
        "token_endpoint_auth_method",
        "grant_types",
        "response_types",
    ] {
        if let Some(v) = object.get(key) {
            metadata.insert(key.into(), v.clone());
        }
    }
    let metadata_string = Value::Object(metadata).to_string();
    let uris_string = serde_json::to_string(&uris).unwrap_or_else(|_| "[]".to_owned());
    let now = Timestamp::now();
    if let Err(error) = state
        .depot
        .oauth_client_create(NewOAuthClient {
            client_id: client_id.clone(),
            metadata: metadata_string,
            redirect_uris: uris_string.clone(),
            registered_ip: Some(ip.to_owned()),
            created_at: now,
        })
        .await
    {
        return oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            &error.to_string(),
        );
    }
    let value = json!({
        "client_id": client_id,
        "client_id_issued_at": now.unix_timestamp(),
        "client_name": client_name,
        "redirect_uris": uris,
        "grant_types": [
            "authorization_code",
            "refresh_token",
            "urn:ietf:params:oauth:grant-type:device_code"
        ],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    json_response(StatusCode::CREATED, &value)
}
