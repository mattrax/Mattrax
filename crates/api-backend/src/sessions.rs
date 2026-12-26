//! Sessions: creating them at sign-in, looking them up on each request, keeping
//! their claims fresh, and checking bearer tokens from token providers and
//! Mattrax SSO ID tokens from `mttx` (parts 02, 03).

use std::collections::BTreeMap;

use mttx_api::Problem;
use mttx_api::access::{Caller, Identity, SessionKey, SessionRef};
use mttx_depot::{Expect, NewSession, SessionClaimsUpdate, SessionRecord};
use mttx_domain::{Actor, Email, SessionId, Timestamp};
use ruse::{Errors, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use mttx_config_schema::MATTRAX_PROVIDER;

use crate::access::{CompiledProvider, Origin};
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

pub const SECRET_PURPOSE: &str = "idp-refresh-token";

/// A finished sign-in, as an approval or a session records it. `idp_refresh_token`
/// is sealed under `SECRET_PURPOSE`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    #[serde(flatten)]
    pub identity: Identity,
    pub origin: Origin,
    pub idp_refresh_token: Option<String>,
}

/// The identity a session record describes.
pub fn identity_of(record: &SessionRecord) -> Identity {
    let claims: BTreeMap<String, Value> = serde_json::from_str::<Value>(&record.claims)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .map(|object| object.into_iter().collect())
        .unwrap_or_default();
    Identity {
        actor: Actor {
            provider: record.provider.clone(),
            subject: record.subject.clone(),
            email: record.email.clone(),
        },
        claims,
    }
}

/// The identity from verified claims. Email counts only when the provider
/// marks it verified, and the subject is `sub`.
pub fn identity_from_claims(provider: &str, subject: &str, claims: &Value) -> Identity {
    let email = (claims.get("email_verified").and_then(Value::as_bool) == Some(true))
        .then(|| claims.get("email").and_then(Value::as_str))
        .flatten()
        .and_then(|email| Email::parse(email).ok());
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
        actor: Actor {
            provider: provider.to_owned(),
            subject: subject.to_owned(),
            email,
        },
        claims: claims_map,
    }
}

/// Creates a session for a sign-in and returns its secret, which the caller
/// hands to the browser or the CLI once.
pub async fn create(
    state: &ApiState,
    sign_in: &SignIn,
    jkt: Option<String>,
) -> Result<String, Errors<()>> {
    let secret = crypto::generate_secret(&*state.entropy);
    let id: SessionId = state.new_id();
    let now = state.now();
    let identity = &sign_in.identity;
    let refresh = sign_in
        .idp_refresh_token
        .as_deref()
        .map(|token| token.as_bytes().to_vec());
    let claims = serde_json::to_string(&identity.claims).map_err(internal)?;
    state
        .depot
        .session_create(NewSession {
            id,
            secret_sha256: crypto::hash_secret(&secret),
            jkt,
            provider: identity.actor.provider.clone(),
            origin: sign_in.origin.to_string(),
            subject: identity.actor.subject.clone(),
            email: identity.actor.email.clone(),
            claims,
            claims_checked_at: now,
            idp_refresh_token: refresh,
            created_at: now,
        })
        .await
        .map_err(internal)?;
    Ok(secret)
}

/// Deletes revoked sessions and sessions whose claims were last checked more
/// than `PURGE_AFTER_SECONDS` before `now`. Returns how many were deleted.
pub async fn purge_stale(state: &ApiState, now: Timestamp) -> Result<u64, mttx_depot::Error> {
    state
        .depot
        .session_purge(now.add_seconds(-PURGE_AFTER_SECONDS))
        .await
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
) -> Result<Caller, Errors<()>> {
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
    let session = SessionRef {
        key: Some(SessionKey(record.id.to_string())),
        claims_checked_at: record.claims_checked_at,
    };
    Ok(Caller::__new(identity_of(&record), Some(session)))
}

/// The provider a session's origin names.
pub async fn origin_provider(
    state: &ApiState,
    origin: &Origin,
) -> Result<ProviderRuntime, Errors<()>> {
    match origin {
        Origin::Mattrax => state
            .mattrax
            .clone()
            .ok_or_else(|| expired("this session's origin is unknown", None, None)),
        Origin::Tenant(tenant, provider_id) => {
            let context = state.tenant_context(tenant, false).await?;
            sso::tenant_provider(&context, provider_id).ok_or_else(|| {
                expired(
                    "this session's provider was removed; sign in again",
                    Some(tenant.clone()),
                    None,
                )
            })
        }
    }
}

fn record_origin(record: &SessionRecord) -> Result<Origin, Errors<()>> {
    record
        .origin
        .parse::<Origin>()
        .map_err(|_| expired("this session's origin is unknown", None, None))
}

/// Checks a session against its origin provider: the same provider, within
/// its `max_session_age`. OIDC claims are refreshed once stale, and an OIDC
/// session with no refresh token ends then.
async fn check_origin(
    state: &ApiState,
    record: SessionRecord,
) -> Result<SessionRecord, Errors<()>> {
    let origin = record_origin(&record)?;
    let provider = origin_provider(state, &origin).await?;
    if provider.identity != record.provider {
        return Err(origin_expired(
            "this sign-in's provider no longer accepts it; sign in again",
            &origin,
        ));
    }
    let now = state.now();
    let age = now.unix_timestamp() - record.claims_checked_at.unix_timestamp();
    if age < 0 || age > i64::try_from(provider.max_session_age).unwrap_or(i64::MAX) {
        return Err(session_expired(&origin));
    }
    if age > REFRESH_AFTER_SECONDS && provider.protocol.oidc().is_some() {
        if record.idp_refresh_token.is_none() {
            return Err(session_expired(&origin));
        }
        return refresh(state, &provider, record, &origin).await;
    }
    Ok(record)
}

fn origin_expired(detail: impl Into<String>, origin: &Origin) -> Errors<()> {
    expired(
        detail,
        origin.tenant().cloned(),
        Some(origin.provider_id().to_owned()),
    )
}

fn session_expired(origin: &Origin) -> Errors<()> {
    origin_expired("this sign-in has expired; sign in again", origin)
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
    origin: &Origin,
) -> Result<SessionRecord, Errors<()>> {
    let claim_key = record.id.to_string();
    let claimed = state
        .depot
        .ephemeral_put(
            "session-refresh",
            &claim_key,
            Expect::Absent,
            Some((&[], state.now().add_seconds(30))),
            state.now(),
        )
        .await
        .map_err(internal)?;
    if !claimed {
        let stored = live_session(state, &record, origin).await?;
        return if stored.claims_checked_at > record.claims_checked_at {
            Ok(stored)
        } else {
            Err(refreshing())
        };
    }
    let encrypted = record
        .idp_refresh_token
        .clone()
        .ok_or_else(|| session_expired(origin))?;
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
                .actor
                .email;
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
            live_session(state, &record, origin).await
        }
        Err(sso::RefreshError::Refused) => {
            revoke(state, &record.id).await?;
            Err(session_expired(origin))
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
    origin: &Origin,
) -> Result<SessionRecord, Errors<()>> {
    state
        .depot
        .session_get(&record.id)
        .await
        .map_err(internal)?
        .filter(|stored| stored.revoked_at.is_none())
        .ok_or_else(|| session_expired(origin))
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
) -> Result<Caller, Errors<()>> {
    let issuer = oidc::unverified_issuer(token)
        .ok_or_else(|| unauthorized("the bearer token is malformed"))?;
    let wanted = mttx_config_schema::normalise_issuer(&issuer);
    let providers: Vec<(&str, &str)> = context
        .access
        .providers
        .iter()
        .filter_map(|provider| match provider {
            CompiledProvider::Token {
                issuer: accepted,
                audience,
                identity,
                ..
            } if mttx_config_schema::normalise_issuer(accepted) == wanted => {
                Some((audience.as_str(), identity.as_str()))
            }
            CompiledProvider::Token { .. } | CompiledProvider::SignIn(_) => None,
        })
        .collect();
    if providers.is_empty() {
        return Err(unauthorized(
            "no token provider of this tenant accepts this token",
        ));
    }
    let now = state.now();
    let mut last = BearerError::Signature;
    for (audience, identity_key) in providers {
        match oidc::verify_token(
            &state.issuers,
            &*state.egress,
            now,
            mttx_egress::Policy::Safe,
            &issuer,
            token,
            oidc::Check::bearer(audience),
        )
        .await
        {
            Ok(claims) => {
                let subject = claims
                    .get("sub")
                    .and_then(Value::as_str)
                    .ok_or_else(|| unauthorized("the bearer token has no subject"))?
                    .to_owned();
                let identity = identity_from_claims(identity_key, &subject, &claims);
                return Ok(Caller::__new(identity, None));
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

/// Checks a Mattrax SSO ID token `mttx` presents for its Mattrax account:
/// issued by Cloud Services for this server, unexpired, and bound by `cnf.jkt`
/// to the key that signed the request's DPoP proof. Its claims were checked
/// when it was issued.
pub async fn mattrax_token(state: &ApiState, token: &str, jkt: &str) -> Result<Caller, Errors<()>> {
    let rejected = || {
        expired(
            "this Mattrax sign-in has expired or isn't for this server; sign in again",
            None,
            Some(MATTRAX_PROVIDER.to_owned()),
        )
    };
    let mattrax = state.mattrax.as_ref().ok_or_else(rejected)?;
    let oidc = mattrax.protocol.oidc().ok_or_else(rejected)?;
    let claims = oidc::verify_token(
        &state.issuers,
        &*state.egress,
        state.now(),
        mttx_egress::Policy::Trusted,
        &oidc.issuer,
        token,
        oidc::Check::bearer(&oidc.client_id),
    )
    .await
    .map_err(|error| match error {
        BearerError::Unreachable(message) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "idp-unavailable",
            format!("Mattrax Cloud Services is having an issue, try again: {message}"),
        ),
        _ => rejected(),
    })?;
    if claims.pointer("/cnf/jkt").and_then(Value::as_str) != Some(jkt) {
        return Err(unauthorized(
            "this token isn't for the key that signed the request",
        ));
    }
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|subject| !subject.is_empty())
        .ok_or_else(rejected)?;
    let time = |name: &str| {
        claims
            .get(name)
            .and_then(Value::as_i64)
            .and_then(|seconds| Timestamp::from_unix_timestamp(seconds).ok())
            .ok_or_else(rejected)
    };
    let issued = time("iat")?;
    let now = state.now();
    Ok(Caller::__new(
        identity_from_claims(&mattrax.identity, subject, &claims),
        Some(SessionRef {
            key: None,
            claims_checked_at: issued.min(now),
        }),
    ))
}
