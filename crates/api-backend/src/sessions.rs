//! Sessions: creating them at sign-in, looking them up on each request, keeping
//! their claims fresh, and checking bearer tokens from token providers (parts 02, 03).

use std::collections::BTreeMap;

use mttx_api::Problem;
use mttx_depot::{NewSession, SessionClaimsUpdate, SessionRecord};
use mttx_domain::{Email, SessionId, Timestamp};
use ruse::{Errors, StatusCode};
use serde_json::Value;

use mttx_config_schema::MATTRAX_PROVIDER;

use crate::access::{Identity, SessionRef, Who};
use crate::approvals::PollError;
use crate::auth::{
    TenantContext, internal, problem, problem_with, session_expired as expired, unauthorized,
    unauthorized_code,
};
use crate::crypto;
use crate::oidc::{self, BearerError};
use crate::sso::{self, ProviderRuntime};
use crate::state::ApiState;

/// Claims older than this are refreshed with the IdP before a request uses them.
pub const REFRESH_AFTER_SECONDS: i64 = 300;

/// Sessions are purged this long after their claims were last checked.
pub const PURGE_AFTER_SECONDS: i64 = 90 * 24 * 3600;

const SECRET_PURPOSE: &str = "idp-refresh-token";

/// The identity a session record describes.
pub fn identity_of(record: &SessionRecord) -> Identity {
    let claims: BTreeMap<String, Value> = serde_json::from_str::<Value>(&record.claims)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .map(|object| object.into_iter().collect())
        .unwrap_or_default();
    Identity {
        provider: record.provider.clone(),
        subject: record.subject.clone(),
        email: record.email.as_ref().map(|email| email.as_str().to_owned()),
        claims,
    }
}

/// The identity from verified claims. Email counts only when the provider
/// marks it verified, and the subject is `sub`.
pub fn identity_from_claims(provider: &str, subject: &str, claims: &Value) -> Identity {
    let email = (claims.get("email_verified").and_then(Value::as_bool) == Some(true))
        .then(|| claims.get("email").and_then(Value::as_str))
        .flatten()
        .map(str::to_ascii_lowercase);
    let claims_map = claims
        .as_object()
        .map(|object| {
            object
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    Identity {
        provider: provider.to_owned(),
        subject: subject.to_owned(),
        email,
        claims: claims_map,
    }
}

/// Creates a session for a sign-in and returns its secret, which the caller
/// hands to the browser or the CLI once.
pub async fn create(
    state: &ApiState,
    identity: &Identity,
    origin: &str,
    jkt: Option<String>,
    idp_refresh_token: Option<&str>,
) -> Result<String, Errors<()>> {
    let secret = crypto::generate_secret(&*state.entropy);
    let id: SessionId = state.new_id();
    let now = state.now();
    let refresh = match idp_refresh_token {
        Some(token) => Some(
            state
                .crypto
                .encrypt_string(SECRET_PURPOSE, token)
                .map_err(internal)?
                .into_bytes(),
        ),
        None => None,
    };
    let claims = serde_json::to_string(&identity.claims).map_err(internal)?;
    state
        .depot
        .session_create(NewSession {
            id,
            secret_sha256: crypto::hash_secret(&secret),
            jkt,
            provider: identity.provider.clone(),
            origin: origin.to_owned(),
            subject: identity.subject.clone(),
            email: identity
                .email
                .as_deref()
                .and_then(|email| Email::parse(email).ok()),
            claims,
            claims_checked_at: now,
            idp_refresh_token: refresh,
            created_at: now,
        })
        .await
        .map_err(internal)?;
    Ok(secret)
}

/// Revokes a session by id. Returns whether it was live.
pub async fn revoke(state: &ApiState, id: &SessionId) -> Result<bool, Errors<()>> {
    state
        .depot
        .session_revoke(id, state.now())
        .await
        .map_err(internal)
}

/// Looks up a session by its secret and checks it. A session must be
/// presented with the proof it was bound to, and its origin provider must
/// still accept it.
pub async fn authenticate(
    state: &ApiState,
    secret: &str,
    jkt: Option<&str>,
) -> Result<Who, Errors<()>> {
    let record = state
        .depot
        .session_by_secret(&crypto::hash_secret(secret))
        .await
        .map_err(internal)?
        .filter(|record| record.revoked_at.is_none())
        .ok_or_else(|| {
            unauthorized_code("session-revoked", "this session has ended; sign in again")
        })?;
    match (record.jkt.as_deref(), jkt) {
        (None, None) => {}
        (Some(bound), Some(presented)) if bound == presented => {}
        _ => {
            return Err(unauthorized(
                "this session isn't for the key that signed the request",
            ));
        }
    }
    let record = check_origin(state, record).await?;
    let identity = identity_of(&record);
    let session = SessionRef {
        id: record.id.clone(),
        origin: record.origin.clone(),
        claims_checked_at: record.claims_checked_at,
    };
    Ok(Who {
        identity,
        session: Some(session),
    })
}

/// The provider a session's origin names: `mattrax` or `<tenant>/<provider>`.
pub async fn origin_provider(
    state: &ApiState,
    origin: &str,
) -> Result<ProviderRuntime, Errors<()>> {
    let unknown = || expired("this session's origin is unknown", None, None);
    if origin == MATTRAX_PROVIDER {
        return state.mattrax.clone().ok_or_else(unknown);
    }
    let (tenant_raw, provider_id) = origin.split_once('/').ok_or_else(unknown)?;
    let tenant = mttx_domain::TenantId::parse(tenant_raw).map_err(|_| unknown())?;
    let context = state.tenant_context(&tenant, false).await?;
    sso::tenant_provider(state, &context, provider_id)?.ok_or_else(|| {
        expired(
            "this session's provider was removed; sign in again",
            Some(tenant),
            None,
        )
    })
}

/// The tenant and provider a session's origin signs in again through with
/// `POST /auth/sso/start`.
fn sign_in_again(origin: &str) -> (Option<mttx_domain::TenantId>, Option<String>) {
    if origin == MATTRAX_PROVIDER {
        return (None, Some(MATTRAX_PROVIDER.to_owned()));
    }
    match origin
        .split_once('/')
        .and_then(|(tenant, _)| mttx_domain::TenantId::parse(tenant).ok())
    {
        Some(tenant) => (Some(tenant), Some(origin.to_owned())),
        None => (None, None),
    }
}

/// Checks a session against its origin provider: the same provider, within
/// its `max_session_age`. OIDC claims are refreshed once stale, and an OIDC
/// session with no refresh token ends then, as an exchanged session does.
async fn check_origin(
    state: &ApiState,
    record: SessionRecord,
) -> Result<SessionRecord, Errors<()>> {
    let provider = origin_provider(state, &record.origin).await?;
    if provider.identity != record.provider {
        let (tenant, provider) = sign_in_again(&record.origin);
        return Err(expired(
            "this sign-in's provider no longer accepts it; sign in again",
            tenant,
            provider,
        ));
    }
    let now = state.now();
    let age = now.unix_timestamp() - record.claims_checked_at.unix_timestamp();
    if age < 0 || age > i64::try_from(provider.max_session_age).unwrap_or(i64::MAX) {
        return Err(session_expired(&record));
    }
    if age > REFRESH_AFTER_SECONDS && provider.oidc.is_some() {
        if record.idp_refresh_token.is_none() {
            return Err(session_expired(&record));
        }
        return refresh(state, &provider, record).await;
    }
    Ok(record)
}

fn session_expired(record: &SessionRecord) -> Errors<()> {
    let (tenant, provider) = sign_in_again(&record.origin);
    expired(
        format!(
            "this sign-in has expired for origin '{}'; sign in again",
            record.origin
        ),
        tenant,
        provider,
    )
}

/// Refreshes a session's claims with its IdP. Only the request that wins the
/// claim asks the IdP and writes, so a rotating refresh token is used once. A
/// request that loses it uses the winner's claims once they're written, and
/// otherwise answers `503 session-refreshing`: it never runs on claims older
/// than the refresh interval. A refusal ends the session; a network failure
/// is a `503`.
async fn refresh(
    state: &ApiState,
    provider: &ProviderRuntime,
    record: SessionRecord,
) -> Result<SessionRecord, Errors<()>> {
    let claim_key = record.id.to_string();
    let claimed = state
        .depot
        .ephemeral_insert(
            "session-refresh",
            &claim_key,
            &[],
            state.now().add_seconds(30),
            state.now(),
        )
        .await
        .map_err(internal)?;
    if !claimed {
        let stored = live_session(state, &record).await?;
        return if stored.claims_checked_at > record.claims_checked_at {
            Ok(stored)
        } else {
            Err(refreshing())
        };
    }
    let encrypted = record
        .idp_refresh_token
        .clone()
        .ok_or_else(|| session_expired(&record))?;
    let token = state
        .crypto
        .decrypt_string(
            SECRET_PURPOSE,
            std::str::from_utf8(&encrypted).map_err(internal)?,
        )
        .map_err(internal)?;
    match sso::refresh_claims(state, provider, &record, &token).await {
        Ok(outcome) => {
            let email = identity_from_claims(&record.provider, &record.subject, &outcome.claims)
                .email
                .and_then(|email| Email::parse(&email).ok());
            let update = SessionClaimsUpdate {
                claims: serde_json::to_string(&outcome.claims).map_err(internal)?,
                email,
                claims_checked_at: state.now(),
                idp_refresh_token: outcome
                    .refresh_token
                    .as_deref()
                    .map(|token| {
                        state
                            .crypto
                            .encrypt_string(SECRET_PURPOSE, token)
                            .map(String::into_bytes)
                    })
                    .transpose()
                    .map_err(internal)?,
            };
            state
                .depot
                .session_refresh_claims(&record.id, record.claims_checked_at, update)
                .await
                .map_err(internal)?;
            live_session(state, &record).await
        }
        Err(sso::RefreshError::Refused) => {
            revoke(state, &record.id).await?;
            Err(session_expired(&record))
        }
        Err(sso::RefreshError::Unreachable(message)) => {
            state
                .depot
                .ephemeral_take("session-refresh", &claim_key, state.now())
                .await
                .map_err(internal)?;
            Err(problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "idp-unavailable",
                format!("the identity provider could not be reached: {message}"),
            ))
        }
    }
}

/// The session as stored, or `session-expired` once it's gone or revoked.
async fn live_session(
    state: &ApiState,
    record: &SessionRecord,
) -> Result<SessionRecord, Errors<()>> {
    state
        .depot
        .session_get(&record.id)
        .await
        .map_err(internal)?
        .filter(|stored| stored.revoked_at.is_none())
        .ok_or_else(|| session_expired(record))
}

/// Another request is refreshing this session's claims: retry shortly.
fn refreshing() -> Errors<()> {
    problem_with(
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "session-refreshing",
            "this session's claims are being refreshed with the identity provider; try again",
        ),
        &[("retry-after", "1")],
    )
}

/// Checks a bearer token against the tenant's token providers. A token is
/// accepted by the first provider whose issuer it names and whose audience
/// verifies it.
pub async fn bearer(
    state: &ApiState,
    context: &TenantContext,
    token: &str,
) -> Result<Who, Errors<()>> {
    let issuer = oidc::unverified_issuer(token)
        .ok_or_else(|| unauthorized("the bearer token is malformed"))?;
    let providers = sso::token_providers(state, context, &issuer)?;
    if providers.is_empty() {
        return Err(unauthorized(
            "no token provider of this tenant accepts this token",
        ));
    }
    let now = state.now();
    let mut last = BearerError::NoKey;
    for (audience, identity_key) in providers {
        match oidc::verify_bearer(
            &state.issuers,
            &*state.egress,
            now,
            mttx_egress::Policy::Safe,
            &issuer,
            &audience,
            token,
        )
        .await
        {
            Ok(claims) => {
                let subject = claims
                    .get("sub")
                    .and_then(Value::as_str)
                    .ok_or_else(|| unauthorized("the bearer token has no subject"))?
                    .to_owned();
                let identity = identity_from_claims(&identity_key, &subject, &claims);
                return Ok(Who {
                    identity,
                    session: None,
                });
            }
            Err(BearerError::Unreachable(message)) => {
                return Err(problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "idp-unavailable",
                    format!("the token issuer could not be reached: {message}"),
                ));
            }
            Err(error) => last = error,
        }
    }
    Err(match last {
        BearerError::Malformed => unauthorized("the bearer token is malformed"),
        _ => unauthorized("the bearer token isn't valid for this tenant"),
    })
}

/// A Mattrax account, from a Mattrax SSO ID token whose issuer is Cloud Services and
/// whose audience is this server. Only `verify_mattrax_id_token` builds one.
#[derive(Clone, Debug)]
pub struct VerifiedMattraxToken {
    identity: Identity,
}

impl VerifiedMattraxToken {
    pub fn identity(&self) -> &Identity {
        &self.identity
    }
}

/// Why a Mattrax SSO ID token didn't verify.
#[derive(Debug)]
pub enum IdTokenError {
    /// The token is malformed, expired, signed by another key, for another audience or
    /// issuer, a creation grant, or Cloud Services is off.
    Invalid,
    /// Cloud Services' keys couldn't be fetched.
    Unreachable(String),
}

/// Which kind of Mattrax SSO token a caller expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MattraxToken {
    /// An ID token `mttx` exchanges for a session.
    IdToken,
    /// A token Cloud Services sends in `authorize`.
    Authorize,
}

/// Verifies a Mattrax SSO token of `kind` for this server.
pub async fn verify_mattrax_id_token(
    state: &ApiState,
    id_token: &str,
    kind: MattraxToken,
) -> Result<VerifiedMattraxToken, IdTokenError> {
    let mattrax = state.mattrax.as_ref().ok_or(IdTokenError::Invalid)?;
    let Some(oidc) = &mattrax.oidc else {
        return Err(IdTokenError::Invalid);
    };
    let claims = oidc::verify_typed(
        &state.issuers,
        &*state.egress,
        state.now(),
        mttx_egress::Policy::Trusted,
        (&oidc.issuer, &oidc.client_id),
        id_token,
        match kind {
            MattraxToken::IdToken => oidc::bearer_type_allowed,
            MattraxToken::Authorize => oidc::authorize_type_allowed,
        },
    )
    .await
    .map_err(|error| match error {
        BearerError::Unreachable(message) => IdTokenError::Unreachable(format!(
            "Mattrax Cloud Services is having an issue, try again: {message}"
        )),
        _ => IdTokenError::Invalid,
    })?;
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|subject| !subject.is_empty())
        .ok_or(IdTokenError::Invalid)?;
    Ok(VerifiedMattraxToken {
        identity: identity_from_claims(&mattrax.identity, subject, &claims),
    })
}

/// Exchanges a Mattrax SSO ID token for this server for a DPoP-bound session
/// through `mattrax` (RFC 8693). The session has no refresh token, so it ends
/// at its first claims recheck.
pub async fn exchange(state: &ApiState, id_token: &str, jkt: &str) -> Result<String, PollError> {
    let verified = verify_mattrax_id_token(state, id_token, MattraxToken::IdToken)
        .await
        .map_err(|error| match error {
            IdTokenError::Unreachable(message) => PollError::Server(message),
            IdTokenError::Invalid => PollError::InvalidGrant,
        })?;
    create(
        state,
        verified.identity(),
        MATTRAX_PROVIDER,
        Some(jkt.to_owned()),
        None,
    )
    .await
    .map_err(|_| PollError::Server("could not create the session".to_owned()))
}

/// The newest session's claims timestamp, for tests and diagnostics.
pub fn age_seconds(now: Timestamp, checked_at: Timestamp) -> i64 {
    now.unix_timestamp() - checked_at.unix_timestamp()
}
