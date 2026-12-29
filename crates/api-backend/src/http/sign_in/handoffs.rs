//! Handoffs: one flow for the CLI and Android (part 02, "Handoffs").
//!
//! An handoff is a row in `ephemeral_values` under kind `handoff`. The
//! sans-IO machine in `handoff_machine` decides every transition; this module
//! loads, runs and applies it.

use android_dm_policy::ManagementMode;
use mttx_api::access::Identity;
use mttx_api::{
    DeviceAuthorization, DeviceOwnership, HandoffContext, HandoffOutcome, HandoffSubject,
    HandoffTenant, PostOAuthTokenError, TokenResponse,
};
use mttx_authz::Caller;
use mttx_depot::{EnrolledUser, Expect};
use mttx_domain::audit::{AuditActor, Credential, Outcome, RequestOrigin};
use mttx_domain::{EnrollmentSessionId, Identifier, Permission, TenantId, Timestamp};
use mttx_machine::{Cx, Transition, run};
use ruse::{Errors, StatusCode};

use crate::crypto::{self, SecretCrypto};
use crate::http::sign_in::auth::{NOT_GRANTED, record, record_sign_in_refused, record_signed_in};
use crate::http_util::{bad_request, forbidden, internal, problem, unauthorized_code};
use crate::identity::access::CompiledAccess;
pub use crate::identity::handoff_machine::AndroidDevice;
use crate::identity::handoff_machine::{
    self, CLI_TTL_SECONDS, Decided, Decision, Event, Handoff, HandoffBase, HandoffState, Refusal,
    Subject,
};
use crate::identity::sessions::{self};
use crate::identity::sign_in::SignIn;
use crate::identity::sso;
use crate::state::ApiState;

pub use crate::identity::handoff_machine::normalize_code;

pub const KIND: &str = "handoff/1";
pub const HANDOFF_COOKIE: &str = "__Host-mattrax_handoff";
pub const POLL_INTERVAL_SECONDS: u64 = 5;

struct HandoffEntropy<'a>(&'a dyn mttx_domain::Entropy);

impl mttx_machine::Entropy for HandoffEntropy<'_> {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.0.fill_bytes(dst);
    }
}

fn cx<'a>(state: &ApiState, entropy: &'a HandoffEntropy<'a>) -> Cx<'a> {
    Cx {
        now: state.now().to_offset_date_time(),
        entropy,
    }
}

fn display_code(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..])
}

fn random_id(state: &ApiState) -> String {
    let bytes = crypto::random_bytes::<18>(&*state.time.entropy);
    SecretCrypto::base64url(&bytes)
}

fn hash_hex(secret: &str) -> String {
    hex::encode(crate::identity::tokens::hash_secret(secret))
}

fn not_found() -> Errors<()> {
    unauthorized_code(
        "handoff-not-found",
        "this handoff has ended or never existed",
    )
}

/// Loads a handoff the browser can still act on. A denied handoff has ended, so it reads as
/// not found; only the device's token poll sees it, to learn it was refused.
async fn load_open(state: &ApiState, id: &str) -> Result<(HandoffState, Vec<u8>), Errors<()>> {
    match load(state, id).await? {
        Some((handoff, raw)) if !matches!(handoff, HandoffState::Denied { .. }) => {
            Ok((handoff, raw))
        }
        _ => Err(not_found()),
    }
}

async fn load(state: &ApiState, id: &str) -> Result<Option<(HandoffState, Vec<u8>)>, Errors<()>> {
    let Some(raw) = state
        .store
        .depot
        .ephemeral_get(KIND, id, state.now())
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let handoff: HandoffState = serde_json::from_slice(&raw).map_err(internal)?;
    Ok(Some((handoff, raw)))
}

async fn apply_transition(
    state: &ApiState,
    id: &str,
    transition: Transition<Handoff>,
    raw: Option<&[u8]>,
) -> Result<(), Errors<()>> {
    let (from, next) = transition.into_parts();
    if from.is_none() && next.state.is_none() {
        return Ok(());
    }
    let fresh = from.is_none();
    let expect = if fresh {
        Expect::Absent
    } else {
        Expect::Unchanged(raw.ok_or_else(|| internal("missing handoff bytes"))?)
    };
    let write = match next.state {
        Some(new) => Some((
            serde_json::to_vec(&new).map_err(internal)?,
            new.base().expires_at,
        )),
        None => None,
    };
    let written = state
        .store
        .depot
        .ephemeral_put(
            KIND,
            id,
            expect,
            write
                .as_ref()
                .map(|(value, expires_at)| (value.as_slice(), *expires_at)),
            state.now(),
        )
        .await
        .map_err(internal)?;
    match (written, fresh) {
        (true, _) => Ok(()),
        (false, true) => Err(internal("could not record the handoff")),
        (false, false) => Err(problem(
            StatusCode::CONFLICT,
            "handoff-changed",
            "this handoff changed; try again",
        )),
    }
}

fn map_machine_error(error: handoff_machine::Error) -> Errors<()> {
    match error {
        handoff_machine::Error::NotFound => not_found(),
        handoff_machine::Error::Finished | handoff_machine::Error::Denied => problem(
            StatusCode::CONFLICT,
            "handoff-finished",
            "this handoff has already been decided",
        ),
        handoff_machine::Error::Binding => {
            unauthorized_code("handoff-binding", "sign in in this browser first")
        }
        handoff_machine::Error::NotSignedIn => {
            bad_request("handoff-not-signed-in", "sign in before confirming")
        }
        handoff_machine::Error::Forbidden(refusal) => forbidden(refusal.code, refusal.detail),
        handoff_machine::Error::Pending
        | handoff_machine::Error::InvalidGrant
        | handoff_machine::Error::WrongTenant
        | handoff_machine::Error::WrongKey => {
            unauthorized_code("handoff-invalid", "this handoff can't be used here")
        }
    }
}

fn started(transition: &Transition<Handoff>) -> Result<HandoffBase, Errors<()>> {
    transition
        .to()
        .map(HandoffState::base)
        .cloned()
        .ok_or_else(|| internal("the handoff start recorded no state"))
}

pub async fn create_cli(
    state: &ApiState,
    tenant: Option<TenantId>,
) -> Result<DeviceAuthorization, Errors<()>> {
    if let Some(tenant) = &tenant {
        state.env().tenant_context(tenant, false).await?;
    }
    let id = random_id(state);
    let device_secret = crate::identity::tokens::generate_secret(&*state.time.entropy);
    let subject = Subject::Cli {
        device_secret_sha256: hash_hex(&device_secret),
        tenant,
    };
    let entropy = HandoffEntropy(&*state.time.entropy);
    let transition = run::<Handoff>(None, Event::Start { subject }, &cx(state, &entropy))
        .map_err(|error| internal(format!("handoff machine refused start: {error:?}")))?;
    let base = started(&transition)?;
    apply_transition(state, &id, transition, None).await?;
    Ok(DeviceAuthorization {
        device_code: format!("{id}.{device_secret}"),
        user_code: display_code(&base.user_code),
        verification_uri_complete: format!(
            "{}/handoff/{id}",
            state.base_url().trim_end_matches('/')
        ),
        expires_in: u64::try_from(CLI_TTL_SECONDS).unwrap_or(600),
        interval: POLL_INTERVAL_SECONDS,
    })
}

pub async fn context(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
) -> Result<HandoffContext, Errors<()>> {
    let (handoff, _) = load_open(state, id).await?;
    let base = handoff.base();
    let (tenant, providers) = match base.subject.tenant() {
        Some(tenant_id) => {
            let context = state.env().tenant_context(tenant_id, false).await?;
            let providers = sso::sign_in_providers(&state.env(), Some(&context));
            (
                Some(HandoffTenant {
                    id: tenant_id.clone(),
                    name: context.tenant.name.clone(),
                }),
                providers,
            )
        }
        None => (None, sso::sign_in_providers(&state.env(), None)),
    };
    let signed_in = match (&handoff, binding) {
        (
            HandoffState::SignedIn {
                binding: expected,
                sign_in,
                ..
            },
            Some(secret),
        ) if *expected == hash_hex(secret) => Some(sign_in.identity.actor.clone()),
        _ => None,
    };
    Ok(HandoffContext {
        subject: match &base.subject {
            Subject::Cli { .. } => HandoffSubject::Cli,
            Subject::Android { device, .. } => HandoffSubject::Android {
                model: device.model.clone(),
                os: device.os.clone(),
            },
        },
        tenant,
        providers,
        signed_in,
        started_at: base.started_at,
        expires_at: base.expires_at,
    })
}

pub async fn signed_in(
    state: &ApiState,
    id: &str,
    sign_in: SignIn,
    origin: Option<RequestOrigin>,
) -> Result<String, Errors<()>> {
    let (handoff, raw) = load_open(state, id).await?;
    let binding_secret = crate::identity::tokens::generate_secret(&*state.time.entropy);
    let entropy = HandoffEntropy(&*state.time.entropy);
    let transition = run::<Handoff>(
        Some(&handoff),
        Event::SignIn {
            binding: hash_hex(&binding_secret),
            sign_in: sign_in.clone(),
        },
        &cx(state, &entropy),
    )
    .map_err(map_machine_error)?;
    if let Some(tenant) = handoff.base().subject.tenant() {
        let context = state.env().tenant_context(tenant, false).await?;
        if !sso::accepts_identity(&context.access, &sign_in.identity) {
            record_sign_in_refused(state, tenant, &sign_in, origin, NOT_GRANTED).await?;
            return Err(forbidden("not-granted", NOT_GRANTED));
        }
    }
    record_signed_in(state, handoff.base().subject.tenant(), &sign_in, origin).await?;
    apply_transition(state, id, transition, Some(&raw)).await?;
    Ok(binding_secret)
}

pub async fn decide(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
    decision: Decision,
    typed_code: &str,
    ownership: Option<DeviceOwnership>,
    origin: Option<RequestOrigin>,
) -> Result<HandoffOutcome, Errors<()>> {
    let (handoff, raw) = load_open(state, id).await?;
    let ownership = match &handoff {
        HandoffState::SignedIn { base, sign_in, .. } => match &base.subject {
            Subject::Android { tenant, .. } => {
                let context = state.env().tenant_context(tenant, false).await?;
                authorize_device_user(&context.access, &sign_in.identity, ownership)
            }
            Subject::Cli { .. } => Ok(None),
        },
        HandoffState::Pending { .. }
        | HandoffState::Confirmed { .. }
        | HandoffState::Denied { .. } => Ok(None),
    };
    let entropy = HandoffEntropy(&*state.time.entropy);
    let transition = run::<Handoff>(
        Some(&handoff),
        Event::Decide {
            binding: binding.map(hash_hex),
            decision,
            typed_code: typed_code.to_owned(),
            ownership,
        },
        &cx(state, &entropy),
    )
    .map_err(map_machine_error)?;
    if let Some(decided) = handoff_machine::decided(&handoff, transition.to()) {
        record_decision(state, decided, origin).await?;
    }
    let denied = matches!(transition.to(), Some(HandoffState::Denied { .. }));
    apply_transition(state, id, transition, Some(&raw)).await?;
    if denied {
        Ok(HandoffOutcome::Denied)
    } else {
        Ok(HandoffOutcome::Confirmed)
    }
}

/// Records a browser decision on a handoff in the handoff's tenant. A CLI handoff that names no
/// tenant is only traced.
async fn record_decision(
    state: &ApiState,
    decided: Decided,
    origin: Option<RequestOrigin>,
) -> Result<(), Errors<()>> {
    let Some(tenant) = decided.tenant else {
        tracing::info!("handoff decision not attached to a tenant");
        return Ok(());
    };
    let actor = AuditActor::identity(&decided.sign_in.identity.actor, Credential::Cookie, None);
    record(state, tenant, actor, origin, Outcome::Success, decided.data).await
}

fn take_error(error: handoff_machine::Error) -> PostOAuthTokenError {
    match error {
        handoff_machine::Error::Pending => PostOAuthTokenError::AuthorizationPending,
        handoff_machine::Error::Denied => PostOAuthTokenError::AccessDenied,
        handoff_machine::Error::InvalidGrant => PostOAuthTokenError::InvalidGrant,
        handoff_machine::Error::NotFound => PostOAuthTokenError::ExpiredToken,
        _ => PostOAuthTokenError::ServerError,
    }
}

pub async fn token(
    state: &ApiState,
    device_code: &str,
    jkt: &str,
) -> Result<TokenResponse, PostOAuthTokenError> {
    let (id, secret) = device_code
        .split_once('.')
        .ok_or(PostOAuthTokenError::InvalidGrant)?;
    let Some((handoff, raw)) = load(state, id)
        .await
        .map_err(|_| PostOAuthTokenError::ServerError)?
    else {
        return Err(PostOAuthTokenError::ExpiredToken);
    };
    let entropy = HandoffEntropy(&*state.time.entropy);
    let transition = run::<Handoff>(
        Some(&handoff),
        Event::Take {
            device_secret_sha256: hash_hex(secret),
        },
        &cx(state, &entropy),
    )
    .map_err(take_error)?;
    let Some(HandoffState::Confirmed { sign_in, .. }) = transition.from().cloned() else {
        return Err(PostOAuthTokenError::InvalidGrant);
    };
    apply_transition(state, id, transition, Some(&raw))
        .await
        .map_err(|_| PostOAuthTokenError::ExpiredToken)?;
    let actor = sign_in.identity.actor.clone();
    let access_token = sessions::create(&state.env(), &sign_in, Some(jkt.to_owned()))
        .await
        .map_err(|_| PostOAuthTokenError::ServerError)?;
    Ok(TokenResponse {
        access_token,
        token_type: "DPoP".to_owned(),
        actor,
    })
}

fn authorize_device_user(
    access: &CompiledAccess,
    identity: &Identity,
    requested: Option<DeviceOwnership>,
) -> Result<Option<DeviceOwnership>, Refusal> {
    let granted = access.permissions(&Caller {
        identity: identity.clone(),
        session: None,
        expires_at: None,
    });
    let may_manage = granted
        .iter()
        .any(|permission| *permission == Permission::DevicesManage);
    if !mttx_domain::may_enroll(&granted) {
        return Err(Refusal {
            code: "not-granted",
            detail: "this sign-in can't enroll devices in this tenant",
        });
    }
    let ownership = requested.unwrap_or(DeviceOwnership::SelfOwned);
    if ownership == DeviceOwnership::Shared && !may_manage {
        return Err(Refusal {
            code: "shared-needs-manage",
            detail: "only people who manage devices can enroll a shared device",
        });
    }
    Ok(Some(ownership))
}

pub async fn create_android(
    state: &ApiState,
    tenant: &TenantId,
    device: AndroidDevice,
) -> Result<AndroidStart, Errors<()>> {
    let id = EnrollmentSessionId::generate(&*state.time.clock, &*state.time.entropy);
    let entropy = HandoffEntropy(&*state.time.entropy);
    let subject = Subject::Android {
        tenant: tenant.clone(),
        device,
    };
    let transition = run::<Handoff>(None, Event::Start { subject }, &cx(state, &entropy))
        .map_err(|error| internal(format!("handoff machine refused start: {error:?}")))?;
    let base = started(&transition)?;
    apply_transition(state, id.as_str(), transition, None).await?;
    Ok(AndroidStart {
        id,
        user_code: display_code(&base.user_code),
        expires_at: base.expires_at,
    })
}

pub struct AndroidStart {
    pub id: EnrollmentSessionId,
    pub user_code: String,
    pub expires_at: Timestamp,
}

pub struct AndroidGrant {
    pub mode: ManagementMode,
    pub enrolled_user: Option<EnrolledUser>,
}

#[derive(Debug)]
pub enum GrantError {
    Pending,
    Gone,
    WrongTenant,
    WrongKey,
    Failed(String),
}

pub async fn android_grant(
    state: &ApiState,
    id: &str,
    tenant: &TenantId,
    device_key: &str,
) -> Result<AndroidGrant, GrantError> {
    let (handoff, _) = load(state, id)
        .await
        .map_err(|_| GrantError::Failed("could not read the handoff".to_owned()))?
        .ok_or(GrantError::Gone)?;
    let entropy = HandoffEntropy(&*state.time.entropy);
    let transition = run::<Handoff>(
        Some(&handoff),
        Event::Grant {
            tenant: tenant.to_string(),
            device_key: device_key.to_owned(),
        },
        &cx(state, &entropy),
    )
    .map_err(|error| match error {
        handoff_machine::Error::Pending => GrantError::Pending,
        handoff_machine::Error::WrongTenant => GrantError::WrongTenant,
        handoff_machine::Error::WrongKey => GrantError::WrongKey,
        _ => GrantError::Gone,
    })?;
    let Some(HandoffState::Confirmed {
        base,
        sign_in,
        ownership,
    }) = transition.to()
    else {
        return Err(GrantError::Gone);
    };
    let Subject::Android { device, .. } = &base.subject else {
        return Err(GrantError::Gone);
    };
    let enrolled_user = if *ownership == Some(DeviceOwnership::Shared) {
        None
    } else {
        let actor = &sign_in.identity.actor;
        Some(EnrolledUser {
            provider: actor.provider.clone(),
            subject: actor.subject.clone(),
            email: actor.email.as_ref().map(ToString::to_string),
        })
    };
    Ok(AndroidGrant {
        mode: device.mode,
        enrolled_user,
    })
}
