//! Approvals: one flow for the CLI and Android (part 02, "Approvals").
//!
//! An approval is a row in `ephemeral_values` under kind `approval`. A browser
//! signs in, then the approver types the code the terminal shows and approves.
//! The terminal then exchanges its device code for a DPoP-bound session.

use mttx_api::{
    ApprovalChoice, ApprovalContext, ApprovalIdentity, ApprovalKind, ApprovalState, ApprovalTenant,
    DeviceAuthorization, DeviceUser,
};
use mttx_domain::{Sha256, TenantId, Timestamp};
use ruse::{Errors, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256 as Sha256Hasher};

use crate::crypto::SecretCrypto;

use crate::access::Identity;
use crate::auth::{bad_request, internal, problem, unauthorized_code};
use crate::crypto;
use crate::sessions;
use crate::sso::{self, SignedIn};
use crate::state::ApiState;

/// Kind of `ephemeral_values` rows holding approvals.
pub const KIND: &str = "approval";
/// How long a CLI approval lasts.
pub const CLI_TTL_SECONDS: i64 = 600;
/// Name of the cookie binding an approval to the browser that signed in.
pub const APPROVAL_COOKIE: &str = "__Host-mattrax_approval";
/// Seconds between polls the terminal is asked to wait.
pub const POLL_INTERVAL_SECONDS: u64 = 5;

const CODE_ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// What an approval holds between requests.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Approval {
    /// `cli` or `android`.
    pub kind: String,
    pub tenant: Option<String>,
    /// `pending`, `signed-in` or `approved`.
    pub state: String,
    /// The code the terminal shows and the approver types, without the dash.
    pub user_code: String,
    /// SHA-256 (hex) of the device code's secret. CLI only.
    pub device_secret_sha256: Option<String>,
    /// SHA-256 (hex) of the approval-binding cookie's secret, once signed in.
    pub binding: Option<String>,
    /// The identity the browser signed in as.
    pub identity: Option<StoredIdentity>,
    pub device_user: Option<String>,
    pub started_at: i64,
    pub expires_at: i64,
}

/// The identity an approval records at sign-in.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredIdentity {
    pub provider: String,
    pub subject: String,
    pub email: Option<String>,
    pub claims: serde_json::Value,
    /// The origin a session created from this approval records.
    pub origin: String,
    /// The IdP's refresh token, encrypted, if the IdP issued one.
    pub refresh_token: Option<String>,
}

fn random_code(state: &ApiState) -> String {
    let bytes = crypto::random_bytes::<8>(&*state.entropy);
    let mut out = String::new();
    for byte in bytes {
        let choice = usize::from(byte) % CODE_ALPHABET.len();
        out.push(char::from(CODE_ALPHABET[choice]));
    }
    out
}

fn display_code(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..])
}

/// Codes are compared without dashes or case.
pub fn normalize_code(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

fn random_id(state: &ApiState) -> String {
    let bytes = crypto::random_bytes::<18>(&*state.entropy);
    SecretCrypto::base64url(&bytes)
}

fn sha256_of(bytes: &[u8]) -> Result<Sha256, Errors<()>> {
    Sha256::from_hex(hex::encode(Sha256Hasher::digest(bytes))).map_err(internal)
}

async fn load(state: &ApiState, id: &str) -> Result<Option<(Approval, Vec<u8>)>, Errors<()>> {
    let Some(raw) = state
        .depot
        .ephemeral_get(KIND, id, state.now())
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let approval: Approval = serde_json::from_slice(&raw).map_err(internal)?;
    Ok(Some((approval, raw)))
}

async fn save(state: &ApiState, id: &str, approval: &Approval, expected: &[u8]) -> Result<(), Errors<()>> {
    let value = serde_json::to_vec(approval).map_err(internal)?;
    let replaced = state
        .depot
        .ephemeral_update(KIND, id, &sha256_of(expected)?, &value, state.now())
        .await
        .map_err(internal)?;
    if replaced {
        Ok(())
    } else {
        Err(problem(StatusCode::CONFLICT, "approval-changed", "this approval changed; try again"))
    }
}

/// Starts a CLI device authorization. Returns the device code the terminal
/// polls with, the user code it shows, and the page the approver opens.
pub async fn create_cli(
    state: &ApiState,
    tenant: Option<TenantId>,
) -> Result<DeviceAuthorization, Errors<()>> {
    if let Some(tenant) = &tenant {
        state.tenant_context(tenant, false).await?;
    }
    let id = random_id(state);
    let device_secret = crypto::generate_secret(&*state.entropy);
    let user_code = random_code(state);
    let now = state.now();
    let approval = Approval {
        kind: "cli".to_owned(),
        tenant: tenant.map(|tenant| tenant.to_string()),
        state: "pending".to_owned(),
        user_code: user_code.clone(),
        device_secret_sha256: Some(hex::encode(crypto::hash_secret(&device_secret))),
        binding: None,
        identity: None,
        device_user: None,
        started_at: now.unix_timestamp(),
        expires_at: now.unix_timestamp() + CLI_TTL_SECONDS,
    };
    let value = serde_json::to_vec(&approval).map_err(internal)?;
    let inserted = state
        .depot
        .ephemeral_insert(KIND, &id, &value, now.add_seconds(CLI_TTL_SECONDS), now)
        .await
        .map_err(internal)?;
    if !inserted {
        return Err(internal("could not record the approval"));
    }
    Ok(DeviceAuthorization {
        device_code: format!("{id}.{device_secret}"),
        user_code: display_code(&user_code),
        verification_uri_complete: format!("{}/approvals/{id}", state.base_url().trim_end_matches('/')),
        expires_in: u64::try_from(CLI_TTL_SECONDS).unwrap_or(600),
        interval: POLL_INTERVAL_SECONDS,
    })
}

fn timestamp(seconds: i64, fallback: Timestamp) -> Timestamp {
    Timestamp::from_unix_timestamp(seconds).unwrap_or(fallback)
}

/// What the approval page shows. `binding` is the approval cookie's secret, if the browser sent one.
pub async fn context(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
) -> Result<ApprovalContext, Errors<()>> {
    let (approval, _) = load(state, id)
        .await?
        .ok_or_else(|| unauthorized_code("approval-not-found", "this approval has ended or never existed"))?;
    let now = state.now();
    let (tenant, providers) = match &approval.tenant {
        Some(raw) => {
            let tenant = TenantId::parse(raw).map_err(internal)?;
            let context = state.tenant_context(&tenant, false).await?;
            let providers = sso::sign_in_providers(state, Some(&context))?.providers;
            (
                Some(ApprovalTenant {
                    id: tenant,
                    name: context.tenant.name.clone(),
                }),
                providers,
            )
        }
        None => (None, sso::sign_in_providers(state, None)?.providers),
    };
    let signed_in = match (&approval.identity, binding) {
        (Some(identity), Some(secret)) if approval.binding.as_deref() == Some(&hex::encode(crypto::hash_secret(secret))) => {
            Some(ApprovalIdentity {
                provider: identity.provider.clone(),
                subject: identity.subject.clone(),
                email: identity.email.as_deref().and_then(|email| mttx_domain::Email::parse(email).ok()),
            })
        }
        _ => None,
    };
    Ok(ApprovalContext {
        kind: if approval.kind == "android" {
            ApprovalKind::Android
        } else {
            ApprovalKind::Cli
        },
        tenant,
        device_model: None,
        device_os: None,
        providers,
        signed_in,
        started_at: timestamp(approval.started_at, now),
        expires_at: timestamp(approval.expires_at, now),
    })
}

/// Records a finished sign-in on the approval. Returns the approval's binding
/// secret, which the caller sets as the approval cookie.
pub async fn signed_in(state: &ApiState, id: &str, signed: &SignedIn) -> Result<String, Errors<()>> {
    let (approval, raw) = load(state, id)
        .await?
        .ok_or_else(|| unauthorized_code("approval-not-found", "this approval has ended or never existed"))?;
    if approval.state != "pending" && approval.state != "signed-in" {
        return Err(problem(StatusCode::CONFLICT, "approval-finished", "this approval has already been decided"));
    }
    let origin = origin_for(state, signed)?;
    if let Some(raw_tenant) = &approval.tenant {
        let tenant = TenantId::parse(raw_tenant).map_err(internal)?;
        let context = state.tenant_context(&tenant, false).await?;
        if !sso::accepts_identity(&context.access, &signed.identity) {
            return Err(crate::auth::forbidden(
                "not-granted",
                "this sign-in isn't granted access to this tenant",
            ));
        }
    } else if !state.login_allows(&signed.identity) {
        return Err(crate::auth::forbidden(
            "login-denied",
            "this sign-in isn't allowed to sign in to the server",
        ));
    }
    let binding_secret = crypto::generate_secret(&*state.entropy);
    let identity = StoredIdentity {
        provider: signed.identity.provider.clone(),
        subject: signed.identity.subject.clone(),
        email: signed.identity.email.clone(),
        claims: serde_json::Value::Object(signed.identity.claims.clone().into_iter().collect()),
        origin,
        refresh_token: match &signed.idp_refresh_token {
            Some(token) => Some(state.crypto.encrypt_string("approval-refresh", token).map_err(internal)?),
            None => None,
        },
    };
    let updated = Approval {
        state: "signed-in".to_owned(),
        binding: Some(hex::encode(crypto::hash_secret(&binding_secret))),
        identity: Some(identity),
        ..approval
    };
    save(state, id, &updated, &raw).await?;
    Ok(binding_secret)
}

/// The origin a session from this sign-in records.
fn origin_for(state: &ApiState, signed: &SignedIn) -> Result<String, Errors<()>> {
    let is_server = signed.provider.id == "server";
    Ok(match (&signed.tenant, is_server) {
        (Some(tenant), true) => format!("server@{tenant}"),
        (Some(tenant), false) => format!("{tenant}/{}", signed.provider.id),
        (None, true) => "server".to_owned(),
        (None, false) => {
            return Err(bad_request("invalid-provider", "a tenant provider needs a tenant start URL"));
        }
    })
    .inspect(|_| {
        let _ = state;
    })
}

/// Approves or denies. Needs the approval cookie and the approver's typed code.
/// A wrong code denies the approval.
pub async fn decide(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
    decision: ApprovalChoice,
    typed_code: &str,
    device_user: Option<DeviceUser>,
) -> Result<ApprovalState, Errors<()>> {
    let (approval, raw) = load(state, id)
        .await?
        .ok_or_else(|| unauthorized_code("approval-not-found", "this approval has ended or never existed"))?;
    let secret = binding.ok_or_else(|| unauthorized_code("approval-binding", "sign in in this browser first"))?;
    if approval.binding.as_deref() != Some(&hex::encode(crypto::hash_secret(secret))) {
        return Err(unauthorized_code("approval-binding", "sign in in this browser first"));
    }
    if approval.state != "signed-in" {
        return Err(bad_request("approval-not-signed-in", "sign in before approving"));
    }
    let matches = normalize_code(typed_code) == approval.user_code;
    if decision == ApprovalChoice::Deny || !matches {
        state.depot.ephemeral_take(KIND, id, state.now()).await.map_err(internal)?;
        return Ok(ApprovalState::Denied);
    }
    let updated = Approval {
        state: "approved".to_owned(),
        device_user: device_user.map(|user| match user {
            DeviceUser::SelfOwned => "self".to_owned(),
            DeviceUser::Shared => "shared".to_owned(),
        }),
        ..approval
    };
    save(state, id, &updated, &raw).await?;
    Ok(ApprovalState::Approved)
}

/// The outcome of a token poll, as RFC 8628 names it.
#[derive(Debug)]
pub enum PollError {
    AuthorizationPending,
    AccessDenied,
    ExpiredToken,
    InvalidGrant,
    Server(String),
}

/// Exchanges an approved device code for a session. `jkt` is the proof's key thumbprint.
pub async fn token(state: &ApiState, device_code: &str, jkt: &str) -> Result<String, PollError> {
    let (id, secret) = device_code.split_once('.').ok_or(PollError::InvalidGrant)?;
    let Some((approval, raw)) = load(state, id).await.map_err(|_| PollError::Server("could not read the approval".to_owned()))? else {
        return Err(PollError::ExpiredToken);
    };
    if approval.device_secret_sha256.as_deref() != Some(hex::encode(crypto::hash_secret(secret)).as_str()) {
        return Err(PollError::InvalidGrant);
    }
    match approval.state.as_str() {
        "pending" | "signed-in" => return Err(PollError::AuthorizationPending),
        "denied" => return Err(PollError::AccessDenied),
        _ => {}
    }
    let _ = raw;
    let taken = state
        .depot
        .ephemeral_take(KIND, id, state.now())
        .await
        .map_err(|error| PollError::Server(error.to_string()))?
        .ok_or(PollError::ExpiredToken)?;
    let approved: Approval = serde_json::from_slice(&taken).map_err(|error| PollError::Server(error.to_string()))?;
    let identity = approved
        .identity
        .ok_or(PollError::InvalidGrant)?;
    let refresh = match &identity.refresh_token {
        Some(encrypted) => Some(
            state
                .crypto
                .decrypt_string("approval-refresh", encrypted)
                .map_err(|error| PollError::Server(error.to_string()))?,
        ),
        None => None,
    };
    let via_server = identity.provider == state.server_provider.identity;
    let signed = Identity {
        provider: identity.provider,
        subject: identity.subject,
        email: identity.email,
        claims: identity
            .claims
            .as_object()
            .map(|object| object.clone().into_iter().collect())
            .unwrap_or_default(),
        via_server,
    };
    sessions::create(state, &signed, &identity.origin, Some(jkt.to_owned()), refresh.as_deref())
        .await
        .map_err(|_| PollError::Server("could not create the session".to_owned()))
}

/// The approval cookie value for a binding secret.
pub fn cookie(secret: &str, now_max_age: i64) -> String {
    format!(
        "{APPROVAL_COOKIE}={secret}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={now_max_age}"
    )
}
