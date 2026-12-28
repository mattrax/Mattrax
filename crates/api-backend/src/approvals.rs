//! Approvals: one flow for the CLI and Android (part 02, "Approvals").
//!
//! An approval is a row in `ephemeral_values` under kind `approval`. The
//! sans-IO machine in `approval_machine` decides every transition; this module
//! loads, runs and applies it.

use android_dm_policy::ManagementMode;
use mttx_api::access::{Caller, Identity};
use mttx_api::{
    ApprovalChoice, ApprovalContext, ApprovalState as DecisionState, ApprovalSubject,
    ApprovalTenant, DeviceAuthorization, DeviceOwnership, PostOAuthTokenError, TokenResponse,
};
use mttx_depot::{EnrolledUser, Expect};
use mttx_domain::{EnrollmentSessionId, Identifier, Permission, TenantId, Timestamp};
use mttx_machine::{Cx, Transition, run};
use ruse::{Errors, StatusCode};

use crate::access::CompiledAccess;
pub use crate::approval_machine::AndroidDevice;
use crate::approval_machine::{
    self, Approval, ApprovalBase, ApprovalState, CLI_TTL_SECONDS, Decision, Event, Refusal, Subject,
};
use crate::auth::{bad_request, forbidden, internal, problem, unauthorized_code};
use crate::crypto::{self, SecretCrypto};
use crate::sessions::{self, SignIn};
use crate::sso;
use crate::state::ApiState;

pub use crate::approval_machine::normalize_code;

pub const KIND: &str = "approval/2";
pub const APPROVAL_COOKIE: &str = "__Host-mattrax_approval";
pub const POLL_INTERVAL_SECONDS: u64 = 5;

struct ApprovalEntropy<'a>(&'a dyn mttx_domain::Entropy);

impl mttx_machine::Entropy for ApprovalEntropy<'_> {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.0.fill_bytes(dst);
    }
}

fn cx<'a>(state: &ApiState, entropy: &'a ApprovalEntropy<'a>) -> Cx<'a> {
    Cx {
        now: state.now().to_offset_date_time(),
        entropy,
    }
}

fn display_code(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..])
}

fn random_id(state: &ApiState) -> String {
    let bytes = crypto::random_bytes::<18>(&*state.entropy);
    SecretCrypto::base64url(&bytes)
}

fn hash_hex(secret: &str) -> String {
    hex::encode(crypto::hash_secret(secret))
}

fn not_found() -> Errors<()> {
    unauthorized_code(
        "approval-not-found",
        "this approval has ended or never existed",
    )
}

/// Loads an approval the browser can still act on. A denied approval has ended, so it reads as
/// not found; only the device's token poll sees it, to learn it was refused.
async fn load_open(state: &ApiState, id: &str) -> Result<(ApprovalState, Vec<u8>), Errors<()>> {
    match load(state, id).await? {
        Some((approval, raw)) if !matches!(approval, ApprovalState::Denied { .. }) => {
            Ok((approval, raw))
        }
        _ => Err(not_found()),
    }
}

async fn load(state: &ApiState, id: &str) -> Result<Option<(ApprovalState, Vec<u8>)>, Errors<()>> {
    let Some(raw) = state
        .depot
        .ephemeral_get(KIND, id, state.now())
        .await
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let approval: ApprovalState = serde_json::from_slice(&raw).map_err(internal)?;
    Ok(Some((approval, raw)))
}

async fn apply_transition(
    state: &ApiState,
    id: &str,
    transition: Transition<Approval>,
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
        Expect::Unchanged(raw.ok_or_else(|| internal("missing approval bytes"))?)
    };
    let write = match next.state {
        Some(new) => Some((
            serde_json::to_vec(&new).map_err(internal)?,
            new.base().expires_at,
        )),
        None => None,
    };
    let written = state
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
        (false, true) => Err(internal("could not record the approval")),
        (false, false) => Err(problem(
            StatusCode::CONFLICT,
            "approval-changed",
            "this approval changed; try again",
        )),
    }
}

fn map_machine_error(error: approval_machine::Error) -> Errors<()> {
    match error {
        approval_machine::Error::NotFound => not_found(),
        approval_machine::Error::Finished | approval_machine::Error::Denied => problem(
            StatusCode::CONFLICT,
            "approval-finished",
            "this approval has already been decided",
        ),
        approval_machine::Error::Binding => {
            unauthorized_code("approval-binding", "sign in in this browser first")
        }
        approval_machine::Error::NotSignedIn => {
            bad_request("approval-not-signed-in", "sign in before approving")
        }
        approval_machine::Error::Forbidden(refusal) => forbidden(refusal.code, refusal.detail),
        approval_machine::Error::Pending
        | approval_machine::Error::InvalidGrant
        | approval_machine::Error::WrongTenant
        | approval_machine::Error::WrongKey => {
            unauthorized_code("approval-invalid", "this approval can't be used here")
        }
    }
}

fn started(transition: &Transition<Approval>) -> Result<ApprovalBase, Errors<()>> {
    transition
        .to()
        .map(ApprovalState::base)
        .cloned()
        .ok_or_else(|| internal("the approval start recorded no state"))
}

pub async fn create_cli(
    state: &ApiState,
    tenant: Option<TenantId>,
) -> Result<DeviceAuthorization, Errors<()>> {
    if let Some(tenant) = &tenant {
        state.tenant_context(tenant, false).await?;
    }
    let id = random_id(state);
    let device_secret = crypto::generate_secret(&*state.entropy);
    let subject = Subject::Cli {
        device_secret_sha256: hash_hex(&device_secret),
        tenant,
    };
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(None, Event::Start { subject }, &cx(state, &entropy))
        .map_err(|error| internal(format!("approval machine refused start: {error:?}")))?;
    let base = started(&transition)?;
    apply_transition(state, &id, transition, None).await?;
    Ok(DeviceAuthorization {
        device_code: format!("{id}.{device_secret}"),
        user_code: display_code(&base.user_code),
        verification_uri_complete: format!(
            "{}/approvals/{id}",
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
) -> Result<ApprovalContext, Errors<()>> {
    let (approval, _) = load_open(state, id).await?;
    let base = approval.base();
    let (tenant, providers) = match base.subject.tenant() {
        Some(tenant_id) => {
            let context = state.tenant_context(tenant_id, false).await?;
            let providers = sso::sign_in_providers(state, Some(&context));
            (
                Some(ApprovalTenant {
                    id: tenant_id.clone(),
                    name: context.tenant.name.clone(),
                }),
                providers,
            )
        }
        None => (None, sso::sign_in_providers(state, None)),
    };
    let signed_in = match (&approval, binding) {
        (
            ApprovalState::SignedIn {
                binding: expected,
                sign_in,
                ..
            },
            Some(secret),
        ) if *expected == hash_hex(secret) => Some(sign_in.identity.actor.clone()),
        _ => None,
    };
    Ok(ApprovalContext {
        subject: match &base.subject {
            Subject::Cli { .. } => ApprovalSubject::Cli,
            Subject::Android { device, .. } => ApprovalSubject::Android {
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

pub async fn signed_in(state: &ApiState, id: &str, sign_in: SignIn) -> Result<String, Errors<()>> {
    let (approval, raw) = load_open(state, id).await?;
    let binding_secret = crypto::generate_secret(&*state.entropy);
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        Some(&approval),
        Event::SignIn {
            binding: hash_hex(&binding_secret),
            sign_in: sign_in.clone(),
        },
        &cx(state, &entropy),
    )
    .map_err(map_machine_error)?;
    if let Some(tenant) = approval.base().subject.tenant() {
        let context = state.tenant_context(tenant, false).await?;
        if !sso::accepts_identity(&context.access, &sign_in.identity) {
            return Err(forbidden(
                "not-granted",
                "this sign-in isn't granted access to this tenant",
            ));
        }
    }
    apply_transition(state, id, transition, Some(&raw)).await?;
    Ok(binding_secret)
}

pub async fn decide(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
    decision: ApprovalChoice,
    typed_code: &str,
    ownership: Option<DeviceOwnership>,
) -> Result<DecisionState, Errors<()>> {
    let (approval, raw) = load_open(state, id).await?;
    let ownership = match &approval {
        ApprovalState::SignedIn { base, sign_in, .. } => match &base.subject {
            Subject::Android { tenant, .. } => {
                let context = state.tenant_context(tenant, false).await?;
                authorize_device_user(&context.access, &sign_in.identity, ownership)
            }
            Subject::Cli { .. } => Ok(None),
        },
        ApprovalState::Pending { .. }
        | ApprovalState::Approved { .. }
        | ApprovalState::Denied { .. } => Ok(None),
    };
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        Some(&approval),
        Event::Decide {
            binding: binding.map(hash_hex),
            decision: if decision == ApprovalChoice::Deny {
                Decision::Deny
            } else {
                Decision::Approve
            },
            typed_code: typed_code.to_owned(),
            ownership,
        },
        &cx(state, &entropy),
    )
    .map_err(map_machine_error)?;
    let denied = matches!(transition.to(), Some(ApprovalState::Denied { .. }));
    apply_transition(state, id, transition, Some(&raw)).await?;
    if denied {
        Ok(DecisionState::Denied)
    } else {
        Ok(DecisionState::Approved)
    }
}

fn take_error(error: approval_machine::Error) -> PostOAuthTokenError {
    match error {
        approval_machine::Error::Pending => PostOAuthTokenError::AuthorizationPending,
        approval_machine::Error::Denied => PostOAuthTokenError::AccessDenied,
        approval_machine::Error::InvalidGrant => PostOAuthTokenError::InvalidGrant,
        approval_machine::Error::NotFound => PostOAuthTokenError::ExpiredToken,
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
    let Some((approval, raw)) = load(state, id)
        .await
        .map_err(|_| PostOAuthTokenError::ServerError)?
    else {
        return Err(PostOAuthTokenError::ExpiredToken);
    };
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        Some(&approval),
        Event::Take {
            device_secret_sha256: hash_hex(secret),
        },
        &cx(state, &entropy),
    )
    .map_err(take_error)?;
    let Some(ApprovalState::Approved { sign_in, .. }) = transition.from().cloned() else {
        return Err(PostOAuthTokenError::InvalidGrant);
    };
    apply_transition(state, id, transition, Some(&raw))
        .await
        .map_err(|_| PostOAuthTokenError::ExpiredToken)?;
    let actor = sign_in.identity.actor.clone();
    let access_token = sessions::create(state, &sign_in, Some(jkt.to_owned()))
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
    let granted = access.permissions(&Caller::__new(identity.clone(), None));
    let may_enroll = granted.iter().any(|permission| {
        matches!(
            permission,
            Permission::DevicesSelfEnroll | Permission::DevicesManage
        )
    });
    let may_manage = granted
        .iter()
        .any(|permission| *permission == Permission::DevicesManage);
    if !may_enroll {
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
    let id = EnrollmentSessionId::generate(&*state.clock, &*state.entropy);
    let entropy = ApprovalEntropy(&*state.entropy);
    let subject = Subject::Android {
        tenant: tenant.clone(),
        device,
    };
    let transition = run::<Approval>(None, Event::Start { subject }, &cx(state, &entropy))
        .map_err(|error| internal(format!("approval machine refused start: {error:?}")))?;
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
    let (approval, _) = load(state, id)
        .await
        .map_err(|_| GrantError::Failed("could not read the approval".to_owned()))?
        .ok_or(GrantError::Gone)?;
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        Some(&approval),
        Event::Grant {
            tenant: tenant.to_string(),
            device_key: device_key.to_owned(),
        },
        &cx(state, &entropy),
    )
    .map_err(|error| match error {
        approval_machine::Error::Pending => GrantError::Pending,
        approval_machine::Error::WrongTenant => GrantError::WrongTenant,
        approval_machine::Error::WrongKey => GrantError::WrongKey,
        _ => GrantError::Gone,
    })?;
    let Some(ApprovalState::Approved {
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
