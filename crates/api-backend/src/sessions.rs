//! Sessions: creating them at sign-in, looking them up on each request, keeping
//! their claims fresh, and checking bearer tokens from token providers and
//! Mattrax SSO ID tokens from `mttx` (parts 02, 03).

use std::collections::BTreeSet;

use mttx_api::Problem;
use mttx_api::access::{Caller, SessionKey, SessionRef};
use mttx_depot::Expect;
use mttx_domain::Timestamp;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, Credential, Outcome, RequestOrigin, SessionHint,
};
use ruse::{Errors, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use mttx_config_schema::MATTRAX_PROVIDER;

use crate::access::CompiledProvider;
use crate::access::TenantContext;
use crate::auth::new_event_id;
use crate::crypto;
use crate::http_util::{internal, problem, problem_with, unauthorized, unauthorized_code};
use crate::identity::Origin;
use crate::identity::{SECRET_PURPOSE, SignIn, identity_from_claims};
use crate::oidc::{self, BearerError};
use crate::providers::ProviderRuntime;
use crate::sso::{self};
use crate::state::ApiState;
use mttx_domain::TenantId;

/// Claims older than this are refreshed with the IdP before a request uses them.
pub const REFRESH_AFTER_SECONDS: i64 = 300;

/// Sessions are purged this long after their claims were last checked.
pub const PURGE_AFTER_SECONDS: i64 = 90 * 24 * 3600;

/// The ephemeral kind sessions are stored under, keyed by [`session_key`].
const SESSION_KIND: &str = "session";

/// How long a refresh claim holds before another request may take it over.
const REFRESH_CLAIM_SECONDS: i64 = 30;

/// A session as stored. It is kept until `claims_checked_at` plus
/// `PURGE_AFTER_SECONDS`, so each refresh of its claims extends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSession {
    #[serde(flatten)]
    pub sign_in: SignIn,
    /// The DPoP key thumbprint. `None` for a browser cookie.
    pub jkt: Option<String>,
    pub claims_checked_at: Timestamp,
    pub created_at: Timestamp,
    /// Set while one request refreshes the claims, so the others wait.
    pub refreshing_until: Option<Timestamp>,
}

impl StoredSession {
    fn expires_at(&self) -> Timestamp {
        self.claims_checked_at.add_seconds(PURGE_AFTER_SECONDS)
    }
}

/// The ephemeral key of the session whose secret is `secret`: the hex SHA-256
/// of the secret, so the secret itself is never stored.
pub fn session_key(secret: &str) -> String {
    hex::encode(crypto::hash_secret(secret))
}

/// A session as read, with the bytes it was read as, so a write can require
/// that nothing changed since.
struct Held {
    key: String,
    raw: Vec<u8>,
    session: StoredSession,
}

fn encode(session: &StoredSession) -> Result<Vec<u8>, Errors<()>> {
    serde_json::to_vec(session).map_err(internal)
}

/// Whether the session a secret names is still signed in: its record is stored and unexpired. Unlike
/// `authenticate`, it checks nothing else, so a stream can call it on every poll.
pub async fn is_signed_in(state: &ApiState, secret: &str) -> Result<bool, mttx_depot::Error> {
    let record = state
        .depot
        .ephemeral_get(SESSION_KIND, &session_key(secret), state.now())
        .await?;
    Ok(record.is_some())
}

async fn load(state: &ApiState, key: &str) -> Result<Option<Held>, Errors<()>> {
    let Some(raw) = state
        .depot
        .ephemeral_get(SESSION_KIND, key, state.now())
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let session = serde_json::from_slice(&raw).map_err(internal)?;
    Ok(Some(Held {
        key: key.to_owned(),
        raw,
        session,
    }))
}

/// Writes `session` under `key` when the stored value satisfies `expect`, or
/// deletes the session when `session` is `None`. Returns whether it did.
async fn write(
    state: &ApiState,
    key: &str,
    expect: Expect<'_>,
    session: Option<&StoredSession>,
) -> Result<bool, Errors<()>> {
    let encoded = match session {
        Some(session) => Some((encode(session)?, session.expires_at())),
        None => None,
    };
    state
        .depot
        .ephemeral_put(
            SESSION_KIND,
            key,
            expect,
            encoded
                .as_ref()
                .map(|(bytes, expires_at)| (bytes.as_slice(), *expires_at)),
            state.now(),
        )
        .await
        .map_err(internal)
}

/// Creates a session for a sign-in and returns its secret, which the caller
/// hands to the browser or the CLI once.
pub async fn create(
    state: &ApiState,
    sign_in: &SignIn,
    jkt: Option<String>,
) -> Result<String, Errors<()>> {
    let secret = crypto::generate_secret(&*state.entropy);
    let now = state.now();
    let session = StoredSession {
        sign_in: sign_in.clone(),
        jkt,
        claims_checked_at: now,
        created_at: now,
        refreshing_until: None,
    };
    if !write(state, &session_key(&secret), Expect::Absent, Some(&session)).await? {
        return Err(internal("a session with this secret already exists"));
    }
    Ok(secret)
}

/// Ends the session under `key`. The revocation records `auth.session_revoked` in the tenant
/// its sign-in came through, in the same transaction as the deletion. A session from Mattrax SSO
/// names no tenant, so its revocation is only traced. Revoking one that has ended does nothing.
pub async fn revoke(
    state: &ApiState,
    key: &str,
    origin: Option<RequestOrigin>,
) -> Result<(), Errors<()>> {
    let Some(held) = load(state, key).await? else {
        return Ok(());
    };
    let sign_in = &held.session.sign_in;
    let event = sign_in.origin.tenant().map(|tenant| {
        let credential = if held.session.jkt.is_some() {
            Credential::Dpop
        } else {
            Credential::Cookie
        };
        AuditEvent::new(
            new_event_id(state),
            tenant.clone(),
            state.now(),
            AuditActor::identity(
                &sign_in.identity.actor,
                credential,
                Some(SessionHint::from_session_hash(key)),
            ),
            origin,
            Outcome::Success,
            AuditData::AuthSessionRevoked {},
        )
    });
    if event.is_none() {
        tracing::info!("session revoked without a tenant");
    }
    state
        .depot
        .ephemeral_delete_recorded(SESSION_KIND, key, state.now(), event.as_ref())
        .await
        .map_err(internal)?;
    Ok(())
}

/// Looks up a session by its secret and checks it. A session must be
/// presented with the proof it was bound to, and its origin provider must
/// still accept it.
pub async fn authenticate(
    state: &ApiState,
    secret: &str,
    jkt: Option<&str>,
) -> Result<Caller, Errors<()>> {
    let held = load(state, &session_key(secret)).await?.ok_or_else(|| {
        unauthorized_code("session-revoked", "this session has ended; sign in again")
    })?;
    match (held.session.jkt.as_deref(), jkt) {
        (None, None) => {}
        (Some(bound), Some(presented)) if bound == presented => {}
        _ => {
            return Err(unauthorized(
                "this session isn't for the key that signed the request",
            ));
        }
    }
    let key = held.key.clone();
    let session = check_origin(state, held).await?;
    Ok(Caller::__new(
        session.sign_in.identity,
        Some(SessionRef {
            key: Some(SessionKey(key)),
            claims_checked_at: session.claims_checked_at,
        }),
    ))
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
            .ok_or_else(|| session_expired("this session's origin is unknown", None, None)),
        Origin::Tenant(tenant, provider_id) => {
            let context = state.tenant_context(tenant, false).await?;
            sso::tenant_provider(&context, provider_id).ok_or_else(|| {
                session_expired(
                    "this session's provider was removed; sign in again",
                    Some(tenant.clone()),
                    None,
                )
            })
        }
    }
}

fn origin_expired(detail: impl Into<String>, origin: &Origin) -> Errors<()> {
    session_expired(
        detail,
        origin.tenant().cloned(),
        Some(origin.provider_id().to_owned()),
    )
}

fn session_expired_for(origin: &Origin) -> Errors<()> {
    origin_expired("this sign-in has expired; sign in again", origin)
}

/// Checks a session against its origin provider: the same provider, within
/// its `max_session_age`. OIDC claims are refreshed once stale, and an OIDC
/// session with no refresh token ends then.
async fn check_origin(state: &ApiState, held: Held) -> Result<StoredSession, Errors<()>> {
    let origin = held.session.sign_in.origin.clone();
    let provider = origin_provider(state, &origin).await?;
    if provider.identity != held.session.sign_in.identity.actor.provider {
        return Err(origin_expired(
            "this sign-in's provider no longer accepts it; sign in again",
            &origin,
        ));
    }
    let age = state.now().unix_timestamp() - held.session.claims_checked_at.unix_timestamp();
    if age < 0 || age > i64::try_from(provider.max_session_age).unwrap_or(i64::MAX) {
        return Err(session_expired_for(&origin));
    }
    if age > REFRESH_AFTER_SECONDS && provider.protocol.oidc().is_some() {
        return refresh(state, &provider, held, &origin).await;
    }
    Ok(held.session)
}

/// Refreshes a session's claims with its IdP. Only the request that claims the
/// refresh asks the IdP and writes, so a rotating refresh token is used once. A
/// request that loses the claim uses the winner's claims once they're written,
/// and otherwise answers `503 session-refreshing`: it never runs on claims older
/// than the refresh interval. A refusal ends the session; a network failure is a
/// `503` and leaves the session as it was.
async fn refresh(
    state: &ApiState,
    provider: &ProviderRuntime,
    held: Held,
    origin: &Origin,
) -> Result<StoredSession, Errors<()>> {
    let now = state.now();
    if held
        .session
        .refreshing_until
        .is_some_and(|until| until > now)
    {
        return Err(refreshing());
    }
    let sealed = held
        .session
        .sign_in
        .idp_refresh_token
        .clone()
        .ok_or_else(|| session_expired_for(origin))?;
    let token = state
        .crypto
        .decrypt_string(SECRET_PURPOSE, &sealed)
        .map_err(internal)?;
    let claimed = StoredSession {
        refreshing_until: Some(now.add_seconds(REFRESH_CLAIM_SECONDS)),
        ..held.session.clone()
    };
    let claimed_bytes = encode(&claimed)?;
    if !write(
        state,
        &held.key,
        Expect::Unchanged(&held.raw),
        Some(&claimed),
    )
    .await?
    {
        return match load(state, &held.key).await? {
            None => Err(session_expired_for(origin)),
            Some(stored) if stored.session.claims_checked_at > held.session.claims_checked_at => {
                Ok(stored.session)
            }
            Some(_) => Err(refreshing()),
        };
    }
    let subject = held.session.sign_in.identity.actor.subject.clone();
    let provider_identity = held.session.sign_in.identity.actor.provider.clone();
    match sso::refresh_claims(state, provider, &subject, &token).await {
        Ok(outcome) => {
            let idp_refresh_token = match outcome.refresh_token {
                Some(rotated) => Some(
                    state
                        .crypto
                        .encrypt_string(SECRET_PURPOSE, &rotated)
                        .map_err(internal)?,
                ),
                None => Some(sealed),
            };
            let refreshed = StoredSession {
                sign_in: SignIn {
                    identity: identity_from_claims(&provider_identity, &subject, &outcome.claims),
                    origin: held.session.sign_in.origin.clone(),
                    idp_refresh_token,
                },
                jkt: held.session.jkt.clone(),
                claims_checked_at: state.now(),
                created_at: held.session.created_at,
                refreshing_until: None,
            };
            if !write(
                state,
                &held.key,
                Expect::Unchanged(&claimed_bytes),
                Some(&refreshed),
            )
            .await?
            {
                return Err(session_expired_for(origin));
            }
            Ok(refreshed)
        }
        Err(sso::RefreshError::Refused) => {
            write(state, &held.key, Expect::Unchanged(&claimed_bytes), None).await?;
            Err(session_expired_for(origin))
        }
        Err(sso::RefreshError::Unreachable(message)) => {
            let restored = StoredSession {
                refreshing_until: None,
                ..held.session
            };
            write(
                state,
                &held.key,
                Expect::Unchanged(&claimed_bytes),
                Some(&restored),
            )
            .await?;
            Err(problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "idp-unavailable",
                format!("the identity provider could not be reached: {message}"),
            ))
        }
    }
}

/// The live sessions whose claims are due for a refresh at `now`, and the due
/// sessions another request is refreshing. Keys are `session_key`s.
#[derive(Default)]
pub struct StaleSessions {
    pub due: BTreeSet<String>,
    pub refreshing: BTreeSet<String>,
}

/// Reads the stale sessions, with the same threshold `check_origin` refreshes at.
pub async fn stale(state: &ApiState, now: Timestamp) -> Result<StaleSessions, Errors<()>> {
    let stale_before = now.add_seconds(-REFRESH_AFTER_SECONDS);
    let mut stale = StaleSessions::default();
    for (key, value) in state
        .depot
        .ephemeral_list(SESSION_KIND, now)
        .await
        .map_err(internal)?
    {
        let session: StoredSession = serde_json::from_slice(&value).map_err(internal)?;
        if session.claims_checked_at < stale_before {
            if session.refreshing_until.is_some_and(|until| until > now) {
                stale.refreshing.insert(key.clone());
            }
            stale.due.insert(key);
        }
    }
    Ok(stale)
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
                return Ok(Caller::__new(identity, None).with_expiry(token_expiry(&claims)));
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
        session_expired(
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
    let expires = time("exp")?;
    let now = state.now();
    Ok(Caller::__new(
        identity_from_claims(&mattrax.identity, subject, &claims),
        Some(SessionRef {
            key: None,
            claims_checked_at: issued.min(now),
        }),
    )
    .with_expiry(Some(expires)))
}

/// The `exp` a verified token names, which ends its credential.
fn token_expiry(claims: &Value) -> Option<Timestamp> {
    claims
        .get("exp")
        .and_then(Value::as_i64)
        .and_then(|seconds| Timestamp::from_unix_timestamp(seconds).ok())
}

/// A `401 session-expired` naming the tenant and provider the browser signs
/// in again through, when one can renew the session.
pub fn session_expired<L: ruse::ResponseSet>(
    detail: impl Into<String>,
    tenant: Option<TenantId>,
    provider: Option<String>,
) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "session-expired", detail)
            .with_sign_in(tenant, provider),
        &[],
    )
}

/// The `401 session-expired` for a caller a tenant's access rules no longer
/// accept, naming the tenant's provider that matches the session.
pub(crate) fn tenant_session_expired<L: ruse::ResponseSet>(
    context: &TenantContext,
    caller: &Caller,
) -> Errors<L> {
    problem_with(tenant_session_expired_problem(context, caller), &[])
}

pub(crate) fn tenant_session_expired_problem(context: &TenantContext, caller: &Caller) -> Problem {
    let tenant = &context.tenant.id;
    let provider = caller.session().and_then(|_| {
        context
            .access
            .providers
            .iter()
            .find(|provider| {
                provider
                    .sign_in()
                    .is_some_and(|runtime| runtime.identity == caller.actor().provider)
            })
            .map(|provider| provider.id().to_owned())
    });
    Problem::new(
        StatusCode::UNAUTHORIZED,
        "session-expired",
        "this sign-in has expired for this tenant; sign in again",
    )
    .with_sign_in(Some(tenant.clone()), provider)
}
