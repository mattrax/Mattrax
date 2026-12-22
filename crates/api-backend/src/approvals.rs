//! Approvals: one flow for the CLI and Android (part 02, "Approvals").
//!
//! An approval is a row in `ephemeral_values` under kind `approval`. The
//! sans-IO machine in `approval_machine` decides every transition; this module
//! loads, runs and applies it.

use android_dm_policy::ManagementMode;
use mttx_api::{
    ApprovalChoice, ApprovalContext, ApprovalIdentity, ApprovalKind,
    ApprovalState as DecisionState, ApprovalTenant, DeviceAuthorization, DeviceUser,
};
use mttx_depot::EnrolledUser;
use mttx_domain::{Permission, Sha256, TenantId, Timestamp};
use mttx_machine::{Cx, run};
use ruse::{Errors, StatusCode};
use sha2::{Digest as _, Sha256 as Sha256Hasher};

use crate::access::{Identity, Who};
pub use crate::approval_machine::AndroidDevice;
use crate::approval_machine::{
    self, Approval, ApprovalState, Decision, DeviceUserFact, Event, StoredIdentity,
};
use crate::auth::{bad_request, forbidden, internal, problem, unauthorized_code};
use crate::crypto::{self, SecretCrypto};
use crate::sessions;
use crate::sso::{self, SignedIn};
use crate::state::ApiState;

pub use crate::approval_machine::normalize_code;

pub const KIND: &str = "approval";
pub const CLI_TTL_SECONDS: i64 = 600;
pub const APPROVAL_COOKIE: &str = "__Host-mattrax_approval";
pub const ANDROID_TTL_SECONDS: i64 = 900;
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

fn sha256_of(bytes: &[u8]) -> Result<Sha256, Errors<()>> {
    Sha256::from_hex(hex::encode(Sha256Hasher::digest(bytes))).map_err(internal)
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
    transition: mttx_machine::Transition<Approval>,
    raw: Option<&[u8]>,
) -> Result<(), Errors<()>> {
    let (from, next) = transition.into_parts();
    match (from, next.state) {
        (None, Some(new)) => {
            let expires_at = new.base().expires_at;
            let value = serde_json::to_vec(&new).map_err(internal)?;
            let inserted = state
                .depot
                .ephemeral_insert(KIND, id, &value, expires_at, state.now())
                .await
                .map_err(internal)?;
            if inserted {
                Ok(())
            } else {
                Err(internal("could not record the approval"))
            }
        }
        (Some(_), Some(new)) => {
            let expected = raw.ok_or_else(|| internal("missing approval bytes"))?;
            let expected_sha = sha256_of(expected)?;
            let value = serde_json::to_vec(&new).map_err(internal)?;
            let replaced = state
                .depot
                .ephemeral_update(KIND, id, &expected_sha, &value, state.now())
                .await
                .map_err(internal)?;
            if replaced {
                Ok(())
            } else {
                Err(problem(
                    StatusCode::CONFLICT,
                    "approval-changed",
                    "this approval changed; try again",
                ))
            }
        }
        (Some(_), None) => {
            let expected = raw.ok_or_else(|| internal("missing approval bytes"))?;
            let expected_sha = sha256_of(expected)?;
            let taken = state
                .depot
                .ephemeral_take_if(KIND, id, &expected_sha, state.now())
                .await
                .map_err(internal)?;
            if taken {
                Ok(())
            } else {
                Err(problem(
                    StatusCode::CONFLICT,
                    "approval-changed",
                    "this approval changed; try again",
                ))
            }
        }
        (None, None) => Ok(()),
    }
}

fn map_machine_error(error: approval_machine::Error) -> Errors<()> {
    match error {
        approval_machine::Error::NotFound => unauthorized_code(
            "approval-not-found",
            "this approval has ended or never existed",
        ),
        approval_machine::Error::Finished => problem(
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
        approval_machine::Error::Forbidden { code, detail } => forbidden(&code, detail),
        approval_machine::Error::Pending | approval_machine::Error::InvalidGrant => {
            unauthorized_code("approval-invalid", "this approval can't be used here")
        }
    }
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
    let device_secret_sha256 = hex::encode(crypto::hash_secret(&device_secret));
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        None,
        Event::Start {
            kind: "cli".to_owned(),
            tenant: tenant.map(|tenant| tenant.to_string()),
            device_secret_sha256: Some(device_secret_sha256),
            android: None,
            ttl_seconds: CLI_TTL_SECONDS,
        },
        &cx(state, &entropy),
    )
    .map_err(|error| internal(format!("approval machine refused start: {error:?}")))?;
    apply_transition(state, &id, transition, None).await?;
    let (approval, _) = load(state, &id).await?.ok_or_else(|| {
        unauthorized_code(
            "approval-not-found",
            "this approval has ended or never existed",
        )
    })?;
    let base = approval.base();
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

fn timestamp_or_fallback(timestamp: Timestamp, fallback: Timestamp) -> Timestamp {
    if timestamp.unix_timestamp() == 0 {
        fallback
    } else {
        timestamp
    }
}

pub async fn context(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
) -> Result<ApprovalContext, Errors<()>> {
    let (approval, _) = load(state, id).await?.ok_or_else(|| {
        unauthorized_code(
            "approval-not-found",
            "this approval has ended or never existed",
        )
    })?;
    let now = state.now();
    let base = approval.base();
    let (tenant, providers) = match &base.tenant {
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
    let signed_in = match (&approval, binding) {
        (ApprovalState::SignedIn(signed), Some(secret))
            if signed.binding == hex::encode(crypto::hash_secret(secret)) =>
        {
            Some(ApprovalIdentity {
                provider: signed.identity.provider.clone(),
                subject: signed.identity.subject.clone(),
                email: signed
                    .identity
                    .email
                    .as_deref()
                    .and_then(|email| mttx_domain::Email::parse(email).ok()),
            })
        }
        _ => None,
    };
    Ok(ApprovalContext {
        kind: if base.kind == "android" {
            ApprovalKind::Android
        } else {
            ApprovalKind::Cli
        },
        tenant,
        device_model: base.android.as_ref().map(|device| device.model.clone()),
        device_os: base.android.as_ref().map(|device| device.os.clone()),
        providers,
        signed_in,
        started_at: timestamp_or_fallback(base.started_at, now),
        expires_at: timestamp_or_fallback(base.expires_at, now),
    })
}

pub async fn signed_in(
    state: &ApiState,
    id: &str,
    signed: &SignedIn,
) -> Result<String, Errors<()>> {
    let (approval, raw) = load(state, id).await?.ok_or_else(|| {
        unauthorized_code(
            "approval-not-found",
            "this approval has ended or never existed",
        )
    })?;
    if !approval.signable() {
        return Err(problem(
            StatusCode::CONFLICT,
            "approval-finished",
            "this approval has already been decided",
        ));
    }
    let origin = origin_for(state, signed)?;
    if let Some(raw_tenant) = &approval.base().tenant {
        let tenant = TenantId::parse(raw_tenant).map_err(internal)?;
        let context = state.tenant_context(&tenant, false).await?;
        if !sso::accepts_identity(&context.access, &signed.identity) {
            return Err(forbidden(
                "not-granted",
                "this sign-in isn't granted access to this tenant",
            ));
        }
    } else if !state.login_allows(&signed.identity) {
        return Err(forbidden(
            "login-denied",
            "this sign-in isn't allowed to sign in to the server",
        ));
    }
    let binding_secret = crypto::generate_secret(&*state.entropy);
    let binding = hex::encode(crypto::hash_secret(&binding_secret));
    let identity = StoredIdentity {
        provider: signed.identity.provider.clone(),
        subject: signed.identity.subject.clone(),
        email: signed.identity.email.clone(),
        claims: serde_json::Value::Object(signed.identity.claims.clone().into_iter().collect()),
        origin,
        refresh_token: match &signed.idp_refresh_token {
            Some(token) => Some(
                state
                    .crypto
                    .encrypt_string("approval-refresh", token)
                    .map_err(internal)?,
            ),
            None => None,
        },
    };
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        Some(&approval),
        Event::SignIn { binding, identity },
        &cx(state, &entropy),
    )
    .map_err(map_machine_error)?;
    apply_transition(state, id, transition, Some(&raw)).await?;
    Ok(binding_secret)
}

fn origin_for(state: &ApiState, signed: &SignedIn) -> Result<String, Errors<()>> {
    let is_server = signed.provider.id == "server";
    Ok(match (&signed.tenant, is_server) {
        (Some(tenant), true) => format!("server@{tenant}"),
        (Some(tenant), false) => format!("{tenant}/{}", signed.provider.id),
        (None, true) => "server".to_owned(),
        (None, false) => {
            return Err(bad_request(
                "invalid-provider",
                "a tenant provider needs a tenant start URL",
            ));
        }
    })
    .inspect(|_| {
        let _ = state;
    })
}

pub async fn decide(
    state: &ApiState,
    id: &str,
    binding: Option<&str>,
    decision: ApprovalChoice,
    typed_code: &str,
    device_user: Option<DeviceUser>,
) -> Result<DecisionState, Errors<()>> {
    let (approval, raw) = load(state, id).await?.ok_or_else(|| {
        unauthorized_code(
            "approval-not-found",
            "this approval has ended or never existed",
        )
    })?;
    let binding_hash = binding.map(|secret| hex::encode(crypto::hash_secret(secret)));
    let requested_user = device_user.map(|user| match user {
        DeviceUser::SelfOwned => "self".to_owned(),
        DeviceUser::Shared => "shared".to_owned(),
    });
    let device_user_fact = match approval.signed_in() {
        Some(signed) if signed.base.android.is_some() => {
            authorize_device_user(state, &approval, device_user).await?
        }
        _ => DeviceUserFact::Allowed(requested_user),
    };
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        Some(&approval),
        Event::Decide {
            binding: binding_hash,
            decision: if decision == ApprovalChoice::Deny {
                Decision::Deny
            } else {
                Decision::Approve
            },
            typed_code: typed_code.to_owned(),
            device_user: device_user_fact,
        },
        &cx(state, &entropy),
    )
    .map_err(map_machine_error)?;
    let denied = transition.to().is_none();
    apply_transition(state, id, transition, Some(&raw)).await?;
    if denied {
        Ok(DecisionState::Denied)
    } else {
        Ok(DecisionState::Approved)
    }
}

#[derive(Debug)]
pub enum PollError {
    AuthorizationPending,
    AccessDenied,
    ExpiredToken,
    InvalidGrant,
    Server(String),
}

pub async fn token(state: &ApiState, device_code: &str, jkt: &str) -> Result<String, PollError> {
    let (id, secret) = device_code.split_once('.').ok_or(PollError::InvalidGrant)?;
    let Some((approval, raw)) = load(state, id)
        .await
        .map_err(|_| PollError::Server("could not read the approval".to_owned()))?
    else {
        return Err(PollError::ExpiredToken);
    };
    let secret_hash = hex::encode(crypto::hash_secret(secret));
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = match run::<Approval>(
        Some(&approval),
        Event::Take {
            device_secret_sha256: Some(secret_hash),
        },
        &cx(state, &entropy),
    ) {
        Ok(transition) => transition,
        Err(approval_machine::Error::Pending) => return Err(PollError::AuthorizationPending),
        Err(approval_machine::Error::InvalidGrant) => return Err(PollError::InvalidGrant),
        Err(approval_machine::Error::NotFound) => return Err(PollError::ExpiredToken),
        Err(error) => return Err(PollError::Server(format!("{error:?}"))),
    };
    let approved = transition
        .from()
        .and_then(|state| state.approved())
        .cloned()
        .ok_or(PollError::InvalidGrant)?;
    match apply_transition(state, id, transition, Some(&raw)).await {
        Ok(()) => {}
        Err(_) => return Err(PollError::ExpiredToken),
    }
    let identity = approved.identity;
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
    sessions::create(
        state,
        &signed,
        &identity.origin,
        Some(jkt.to_owned()),
        refresh.as_deref(),
    )
    .await
    .map_err(|_| PollError::Server("could not create the session".to_owned()))
}

pub fn cookie(secret: &str, now_max_age: i64) -> String {
    format!(
        "{APPROVAL_COOKIE}={secret}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={now_max_age}"
    )
}

fn access_identity(state: &ApiState, stored: &StoredIdentity) -> Identity {
    Identity {
        provider: stored.provider.clone(),
        subject: stored.subject.clone(),
        email: stored.email.clone(),
        claims: stored
            .claims
            .as_object()
            .map(|object| object.clone().into_iter().collect())
            .unwrap_or_default(),
        via_server: stored.provider == state.server_provider.identity,
    }
}

async fn authorize_device_user(
    state: &ApiState,
    approval: &ApprovalState,
    requested: Option<DeviceUser>,
) -> Result<DeviceUserFact, Errors<()>> {
    if approval.base().android.is_none() {
        return Ok(DeviceUserFact::Allowed(requested.map(|user| match user {
            DeviceUser::SelfOwned => "self".to_owned(),
            DeviceUser::Shared => "shared".to_owned(),
        })));
    }
    let Some(signed) = approval.signed_in() else {
        return Ok(DeviceUserFact::Allowed(None));
    };
    let raw_tenant = approval
        .base()
        .tenant
        .as_deref()
        .ok_or_else(|| internal("an Android approval has no tenant"))?;
    let tenant = TenantId::parse(raw_tenant).map_err(internal)?;
    let context = state.tenant_context(&tenant, false).await?;
    let who = Who {
        identity: access_identity(state, &signed.identity),
        session: None,
    };
    let granted = context.access.permissions(&who);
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
        return Ok(DeviceUserFact::Refused {
            code: "not-granted".to_owned(),
            detail: "this sign-in can't enroll devices in this tenant".to_owned(),
        });
    }
    match requested {
        Some(DeviceUser::Shared) if !may_manage => Ok(DeviceUserFact::Refused {
            code: "shared-needs-manage".to_owned(),
            detail: "only people who manage devices can enroll a shared device".to_owned(),
        }),
        Some(DeviceUser::Shared) => Ok(DeviceUserFact::Allowed(Some("shared".to_owned()))),
        Some(DeviceUser::SelfOwned) | None => Ok(DeviceUserFact::Allowed(Some("self".to_owned()))),
    }
}

pub async fn create_android(
    state: &ApiState,
    tenant: &TenantId,
    device: AndroidDevice,
) -> Result<AndroidStart, Errors<()>> {
    let id = format!("ens_{}", random_id(state));
    let entropy = ApprovalEntropy(&*state.entropy);
    let transition = run::<Approval>(
        None,
        Event::Start {
            kind: "android".to_owned(),
            tenant: Some(tenant.to_string()),
            device_secret_sha256: None,
            android: Some(device),
            ttl_seconds: ANDROID_TTL_SECONDS,
        },
        &cx(state, &entropy),
    )
    .map_err(|error| internal(format!("approval machine refused start: {error:?}")))?;
    apply_transition(state, &id, transition, None).await?;
    let (approval, _) = load(state, &id).await?.ok_or_else(|| {
        unauthorized_code(
            "approval-not-found",
            "this approval has ended or never existed",
        )
    })?;
    let base = approval.base();
    Ok(AndroidStart {
        id,
        user_code: display_code(&base.user_code),
        expires_at: base.expires_at,
    })
}

pub struct AndroidStart {
    pub id: String,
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
    let Some(device) = approval.base().android.clone() else {
        return Err(GrantError::Gone);
    };
    let Some(approved) = approval.approved() else {
        return Err(GrantError::Pending);
    };
    if approved.base.tenant.as_deref() != Some(tenant.as_str()) {
        return Err(GrantError::WrongTenant);
    }
    if device.device_public_key_spki != device_key {
        return Err(GrantError::WrongKey);
    }
    let enrolled_user = if approved.device_user.as_deref() == Some("shared") {
        None
    } else {
        Some(EnrolledUser {
            provider: approved.identity.provider.clone(),
            subject: approved.identity.subject.clone(),
            email: approved.identity.email.clone(),
        })
    };
    Ok(AndroidGrant {
        mode: device.mode,
        enrolled_user,
    })
}
