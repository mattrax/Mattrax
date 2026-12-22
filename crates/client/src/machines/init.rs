use std::path::PathBuf;

use mttx_api::{
    CommonError, CreateTenantError, CreateTenantResponse, GetDeploymentConfigYamlError,
    GetSessionError, GetTenantError, Health, HealthStatus,
    SessionInfo, TenantView,
};
use mttx_domain::{Tenant, TenantId, Timestamp};
use mttx_machine::{
    Answer, Cx, Embed, Kind, Machine, Next, Wait, WaitEffect, WaitError, WaitEvent, WaitFailure,
    WaitState, embed,
};
use time::{Duration, OffsetDateTime};

use super::sign_in::{SignIn, SignInError, SignInEvent, SignInState};
use crate::client::CLOUD_URL;
use crate::error::CallError;
use crate::init::PendingInit;

#[derive(Clone, Debug)]
pub struct InitContext {
    pub config_path: PathBuf,
    pub pending_path: PathBuf,
    pub server: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InitError {
    Invalid(&'static str),
    Api(String),
    SessionExpired,
    ConfigExists,
    CannotCreateTenants(String),
    WrongIdentity,
    Unhealthy(String),
    File(String),
    Render(String),
}

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Api(message)
            | Self::CannotCreateTenants(message)
            | Self::Unhealthy(message)
            | Self::File(message)
            | Self::Render(message) => f.write_str(message),
            Self::SessionExpired => f.write_str("this sign-in has expired; sign in again"),
            Self::ConfigExists => f.write_str("a configuration already exists"),
            Self::WrongIdentity => f.write_str(
                "signed in as a different account than the one that started this tenant; sign in as that account, or run `mttx init --abandon`",
            ),
        }
    }
}

impl std::error::Error for InitError {}

fn init_error<E: std::fmt::Display>(error: CallError<E>, expired: fn(&E) -> bool) -> InitError {
    match &error {
        CallError::Api(failure) if expired(&failure.error) => InitError::SessionExpired,
        _ => InitError::Api(error.to_string()),
    }
}

#[derive(Clone, Kind)]
pub enum InitState {
    CheckingPath {
        context: InitContext,
    },
    ReadingHealth {
        context: InitContext,
        pending: Option<PendingInit>,
    },
    SigningIn {
        context: InitContext,
        pending: Option<PendingInit>,
        child: SignInState,
        from_wrong_identity: bool,
    },
    CheckingCreator {
        context: InitContext,
        pending: Option<PendingInit>,
        session: Option<SessionInfo>,
        from_wrong_identity: bool,
    },
    WrongIdentity {
        context: InitContext,
        pending: PendingInit,
        expected_provider: String,
        expected_subject: String,
    },
    AskingName {
        context: InitContext,
        pending: Option<PendingInit>,
        session: SessionInfo,
    },
    Reserving {
        context: InitContext,
        pending: PendingInit,
    },
    Creating {
        context: InitContext,
        pending: PendingInit,
    },
    AwaitingLink {
        context: InitContext,
        pending: PendingInit,
        wait: WaitState,
    },
    Exporting {
        context: InitContext,
        pending: PendingInit,
        tenant: Tenant,
    },
    Writing {
        context: InitContext,
        pending: PendingInit,
        tenant: Tenant,
        contents: String,
    },
    Done,
}

#[allow(clippy::large_enum_variant)]
#[derive(Kind)]
pub enum InitEvent {
    Begin { context: InitContext },
    PathsChecked {
        config_exists: bool,
        config_tenant: Option<TenantId>,
        pending: Option<PendingInit>,
    },
    HealthChecked(Result<Health, CallError<CommonError>>),
    SessionChecked(Result<Option<SessionInfo>, CallError<GetSessionError>>),
    SignIn(SignInEvent),
    Continue,
    NameEntered(String),
    PendingWritten(Result<(), String>),
    TenantCreated(Result<CreateTenantResponse, CallError<CreateTenantError>>),
    Polled(Result<TenantView, CallError<GetTenantError>>),
    Due,
    ConfigExported(Result<String, CallError<GetDeploymentConfigYamlError>>),
    Written(Result<(), String>),
}

#[derive(Clone, Debug)]
pub enum InitEffect {
    CheckPath { config_path: PathBuf, pending_path: PathBuf },
    CheckHealth { server: String },
    CheckSession { server: String },
    SignIn(super::sign_in::SignInEffect),
    PromptName,
    WritePending { path: PathBuf, pending: PendingInit },
    RemovePending { path: PathBuf },
    CreateTenant { server: String, tenant_id: TenantId, name: String },
    OpenBrowser { approve_url: String },
    PollTenant { server: String, tenant_id: TenantId },
    ExportConfig { server: String, tenant_id: TenantId },
    WriteConfig { config_path: PathBuf, contents: String },
    Sleep(Duration),
    ReportAlreadyDone { config_path: PathBuf, tenant_id: TenantId },
    ReportWrongIdentity { expected_provider: String, expected_subject: String },
}

pub struct Init;

fn generate_id(cx: &Cx<'_>) -> TenantId {
    let millis = u64::try_from(cx.now.unix_timestamp_nanos() / 1_000_000).unwrap_or(0);
    let mut random = [0u8; 16];
    cx.entropy.fill_bytes(&mut random[6..]);
    let ulid = ulid::Ulid::from_parts(millis, u128::from_be_bytes(random));
    TenantId::parse(format!("tnt_{ulid}")).unwrap_or_else(|_| TenantId::parse("tnt_00000000000000000000000000").expect("constant ULID is valid"))
}

fn offset(timestamp: Timestamp) -> OffsetDateTime {
    timestamp.to_offset_date_time()
}

impl Embed<SignIn> for Init {
    fn lift_effect(effect: crate::machines::sign_in::SignInEffect) -> Self::Effect {
        InitEffect::SignIn(effect)
    }

    fn lift_error(error: SignInError) -> Self::Error {
        InitError::Api(error.to_string())
    }
}

fn after_session(
    context: InitContext,
    pending: Option<PendingInit>,
    session: SessionInfo,
    from_wrong_identity: bool,
    cx: &Cx<'_>,
) -> Result<Next<Init>, InitError> {
    if !session.can_create_tenants {
        return Err(InitError::CannotCreateTenants(format!(
            "this sign-in can't create tenants on {}; the server's `MATTRAX_LOGIN_CLAIM` doesn't match it",
            context.server
        )));
    }
    if let Some(pending) = pending {
        if session.provider != pending.requester_provider
            || session.subject != pending.requester_subject
        {
            if from_wrong_identity {
                return Err(InitError::WrongIdentity);
            }
            return Ok(Next::new(
                Some(InitState::WrongIdentity {
                    context,
                    pending: pending.clone(),
                    expected_provider: pending.requester_provider.clone(),
                    expected_subject: pending.requester_subject.clone(),
                }),
                vec![InitEffect::ReportWrongIdentity {
                    expected_provider: pending.requester_provider,
                    expected_subject: pending.requester_subject,
                }],
            ));
        }
        return Ok(Next::new(
            Some(InitState::Creating {
                context: context.clone(),
                pending: pending.clone(),
            }),
            vec![InitEffect::CreateTenant {
                server: context.server,
                tenant_id: pending.tenant_id,
                name: pending.name,
            }],
        ));
    }
    if let Some(name) = context.name.clone().map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()) {
        let pending = PendingInit {
            server: context.server.clone(),
            name,
            tenant_id: generate_id(cx),
            requester_provider: session.provider.clone(),
            requester_subject: session.subject.clone(),
            approve_url: None,
            expires_at: None,
        };
        return Ok(Next::new(
            Some(InitState::Reserving {
                context: context.clone(),
                pending: pending.clone(),
            }),
            vec![InitEffect::WritePending {
                path: context.pending_path,
                pending,
            }],
        ));
    }
    Ok(Next::new(
        Some(InitState::AskingName {
            context,
            pending: None,
            session,
        }),
        vec![InitEffect::PromptName],
    ))
}

fn start_signin(
    context: InitContext,
    pending: Option<PendingInit>,
    from_wrong_identity: bool,
    cx: &Cx<'_>,
) -> Result<Next<Init>, InitError> {
    let embedded = embed::<Init, SignIn>(None, SignInEvent::Begin { tenant: None }, cx)?;
    let child = embedded
        .state
        .ok_or(InitError::Invalid("sign-in did not start"))?;
    Ok(Next::new(
        Some(InitState::SigningIn {
            context,
            pending,
            child,
            from_wrong_identity,
        }),
        embedded.effects,
    ))
}

fn poll_wait(
    context: InitContext,
    pending: PendingInit,
    state: WaitState,
    event: WaitEvent<()>,
    ready_tenant: Option<Tenant>,
    cx: &Cx<'_>,
) -> Result<Next<Init>, InitError> {
    let next = Wait::<()>::step(Some(&state), event, cx).map_err(|error| {
        InitError::Invalid(match error {
            WaitError::TooEarly => "poll timer fired too early",
            _ => "polling was not waiting",
        })
    })?;
    let wait_state = next
        .state
        .ok_or(InitError::Invalid("polling ended"))?;
    let effect = next
        .effects
        .into_iter()
        .next()
        .ok_or(InitError::Invalid("polling produced no effect"))?;
    match effect {
        WaitEffect::Poll => Ok(Next::new(
            Some(InitState::AwaitingLink {
                context: context.clone(),
                pending: pending.clone(),
                wait: wait_state,
            }),
            vec![InitEffect::PollTenant {
                server: context.server,
                tenant_id: pending.tenant_id,
            }],
        )),
        WaitEffect::Sleep(duration) => Ok(Next::new(
            Some(InitState::AwaitingLink {
                context,
                pending,
                wait: wait_state,
            }),
            vec![InitEffect::Sleep(duration)],
        )),
        WaitEffect::Done(()) => {
            let tenant = ready_tenant.ok_or(InitError::Invalid("approval produced no tenant"))?;
            Ok(Next::new(
                Some(InitState::Exporting {
                    context: context.clone(),
                    pending: pending.clone(),
                    tenant: tenant.clone(),
                }),
                vec![InitEffect::ExportConfig {
                    server: context.server,
                    tenant_id: tenant.id,
                }],
            ))
        }
        WaitEffect::Failed(failure) => match failure {
            WaitFailure::TimedOut => Ok(Next::new(
                Some(InitState::Creating {
                    context: context.clone(),
                    pending: pending.clone(),
                }),
                vec![InitEffect::CreateTenant {
                    server: context.server,
                    tenant_id: pending.tenant_id,
                    name: pending.name,
                }],
            )),
            WaitFailure::Refused => Err(InitError::Api("the approval was refused".to_owned())),
        },
    }
}

impl Machine for Init {
    type State = InitState;
    type Event = InitEvent;
    type Effect = InitEffect;
    type Error = InitError;

    fn step(
        state: Option<&InitState>,
        event: InitEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Self::Error> {
        match (state, event) {
            (None, InitEvent::Begin { context }) => Ok(Next::new(
                Some(InitState::CheckingPath {
                    context: context.clone(),
                }),
                vec![InitEffect::CheckPath {
                    config_path: context.config_path,
                    pending_path: context.pending_path,
                }],
            )),
            (None, _) => Err(InitError::Invalid("init has not started")),
            (Some(InitState::Done), _) => Err(InitError::Invalid("init has finished")),
            (
                Some(InitState::CheckingPath { context }),
                InitEvent::PathsChecked {
                    config_exists,
                    config_tenant,
                    pending,
                },
            ) => {
                if config_exists {
                    if let Some(pending) = &pending
                        && config_tenant.as_ref() == Some(&pending.tenant_id)
                    {
                        return Ok(Next::new(
                            Some(InitState::Done),
                            vec![
                                InitEffect::RemovePending {
                                    path: context.pending_path.clone(),
                                },
                                InitEffect::ReportAlreadyDone {
                                    config_path: context.config_path.clone(),
                                    tenant_id: pending.tenant_id.clone(),
                                },
                            ],
                        ));
                    }
                    return Err(InitError::ConfigExists);
                }
                if pending.is_some() {
                    Ok(Next::new(
                        Some(InitState::CheckingCreator {
                            context: context.clone(),
                            pending,
                            session: None,
                            from_wrong_identity: false,
                        }),
                        vec![InitEffect::CheckSession {
                            server: context.server.clone(),
                        }],
                    ))
                } else {
                    Ok(Next::new(
                        Some(InitState::ReadingHealth {
                            context: context.clone(),
                            pending: None,
                        }),
                        vec![InitEffect::CheckHealth {
                            server: context.server.clone(),
                        }],
                    ))
                }
            }
            (
                Some(InitState::ReadingHealth { context, pending }),
                InitEvent::HealthChecked(result),
            ) => {
                let health = result.map_err(|error| InitError::Api(error.to_string()))?;
                if health.storage != HealthStatus::Ok || health.depot != HealthStatus::Ok {
                    return Err(InitError::Unhealthy(format!(
                        "server '{}' is not healthy (storage: {:?}, database: {:?})",
                        context.server, health.storage, health.depot
                    )));
                }
                Ok(Next::new(
                    Some(InitState::CheckingCreator {
                        context: context.clone(),
                        pending: pending.clone(),
                        session: None,
                        from_wrong_identity: false,
                    }),
                    vec![InitEffect::CheckSession {
                        server: context.server.clone(),
                    }],
                ))
            }
            (
                Some(InitState::CheckingCreator {
                    context,
                    pending,
                    session: None,
                    from_wrong_identity,
                }),
                InitEvent::SessionChecked(result),
            ) => {
                let session = match result {
                    Ok(session) => session,
                    Err(CallError::Api(failure))
                        if matches!(
                            failure.error,
                            GetSessionError::SessionExpired { .. }
                        ) =>
                    {
                        None
                    }
                    Err(error) => return Err(init_error(error, GetSessionError::is_session_expired)),
                };
                if let Some(session) = session {
                    after_session(
                        context.clone(),
                        pending.clone(),
                        session,
                        *from_wrong_identity,
                        cx,
                    )
                } else {
                    start_signin(context.clone(), pending.clone(), *from_wrong_identity, cx)
                }
            }
            (
                Some(InitState::SigningIn {
                    context,
                    pending,
                    child,
                    from_wrong_identity,
                }),
                InitEvent::SignIn(event),
            ) => {
                let previous = child.clone();
                let embedded = embed::<Init, SignIn>(Some(child), event, cx)?;
                let next_child = embedded
                    .state
                    .ok_or(InitError::Invalid("sign-in ended without a state"))?;
                if matches!(next_child, SignInState::Saved) {
                    if let SignInState::Granted {
                        session: Some(session),
                        ..
                    } = previous
                    {
                        after_session(context.clone(), pending.clone(), session, *from_wrong_identity, cx)
                    } else {
                        Err(InitError::Invalid("sign-in saved without a session"))
                    }
                } else {
                    Ok(Next::new(
                        Some(InitState::SigningIn {
                            context: context.clone(),
                            pending: pending.clone(),
                            child: next_child,
                            from_wrong_identity: *from_wrong_identity,
                        }),
                        embedded.effects,
                    ))
                }
            }
            (
                Some(InitState::WrongIdentity {
                    context,
                    pending,
                    ..
                }),
                InitEvent::Continue,
            ) => start_signin(context.clone(), Some(pending.clone()), true, cx),
            (
                Some(InitState::AskingName { context, pending, session }),
                InitEvent::NameEntered(raw),
            ) => {
                let name = raw.trim().to_owned();
                if name.is_empty() {
                    return Ok(Next::new(
                        Some(InitState::AskingName {
                            context: context.clone(),
                            pending: pending.clone(),
                            session: session.clone(),
                        }),
                        vec![InitEffect::PromptName],
                    ));
                }
                let pending = PendingInit {
                    server: context.server.clone(),
                    name,
                    tenant_id: generate_id(cx),
                    requester_provider: session.provider.clone(),
                    requester_subject: session.subject.clone(),
                    approve_url: None,
                    expires_at: None,
                };
                Ok(Next::new(
                    Some(InitState::Reserving {
                        context: context.clone(),
                        pending: pending.clone(),
                    }),
                    vec![InitEffect::WritePending {
                        path: context.pending_path.clone(),
                        pending,
                    }],
                ))
            }
            (
                Some(InitState::Reserving { context, pending }),
                InitEvent::PendingWritten(result),
            ) => {
                result.map_err(InitError::File)?;
                Ok(Next::new(
                    Some(InitState::Creating {
                        context: context.clone(),
                        pending: pending.clone(),
                    }),
                    vec![InitEffect::CreateTenant {
                        server: context.server.clone(),
                        tenant_id: pending.tenant_id.clone(),
                        name: pending.name.clone(),
                    }],
                ))
            }
            (
                Some(InitState::Creating { context, pending }),
                InitEvent::TenantCreated(result),
            ) => {
                let response = result.map_err(|error| init_error(error, CreateTenantError::is_session_expired))?;
                match response {
                    CreateTenantResponse::Created { tenant } => Ok(Next::new(
                        Some(InitState::Exporting {
                            context: context.clone(),
                            pending: pending.clone(),
                            tenant: tenant.clone(),
                        }),
                        vec![InitEffect::ExportConfig {
                            server: context.server.clone(),
                            tenant_id: tenant.id,
                        }],
                    )),
                    CreateTenantResponse::AwaitingApproval {
                        approve_url,
                        expires_at,
                        ..
                    } => {
                        let mut pending = pending.clone();
                        pending.approve_url = Some(approve_url.clone());
                        pending.expires_at = Some(expires_at);
                        let deadline = offset(expires_at);
                        let interval = Duration::seconds(2);
                        let wait = Wait::<()>::step(
                            None,
                            WaitEvent::Start { interval, deadline },
                            cx,
                        )
                        .map_err(|error| {
                            InitError::Invalid(match error {
                                WaitError::ZeroInterval => "poll interval must be positive",
                                _ => "polling was not started",
                            })
                        })?;
                        let wait_state = wait
                            .state
                            .ok_or(InitError::Invalid("polling did not start"))?;
                        let effect = wait
                            .effects
                            .into_iter()
                            .next()
                            .ok_or(InitError::Invalid("polling produced no effect"))?;
                        if !matches!(effect, WaitEffect::Poll) {
                            return Err(InitError::Invalid("polling did not ask to poll"));
                        }
                        Ok(Next::new(
                            Some(InitState::AwaitingLink {
                                context: context.clone(),
                                pending: pending.clone(),
                                wait: wait_state,
                            }),
                            vec![
                                InitEffect::WritePending {
                                    path: context.pending_path.clone(),
                                    pending: pending.clone(),
                                },
                                InitEffect::OpenBrowser {
                                    approve_url: approve_url.clone(),
                                },
                                InitEffect::PollTenant {
                                    server: context.server.clone(),
                                    tenant_id: pending.tenant_id.clone(),
                                },
                            ],
                        ))
                    }
                }
            }
            (
                Some(InitState::AwaitingLink {
                    context,
                    pending,
                    wait,
                }),
                InitEvent::Polled(result),
            ) => {
                let ready_tenant = match result {
                    Ok(view) => Some(view.tenant),
                    Err(CallError::Api(failure))
                        if matches!(
                            failure.error,
                            GetTenantError::TenantNotFound { .. }
                                | GetTenantError::NoAccess { .. }
                                | GetTenantError::InsufficientPermission { .. }
                        ) =>
                    {
                        None
                    }
                    Err(error) => return Err(init_error(error, GetTenantError::is_session_expired)),
                };
                let answer = if ready_tenant.is_some() {
                    Answer::Ready(())
                } else {
                    Answer::Pending
                };
                poll_wait(
                    context.clone(),
                    pending.clone(),
                    *wait,
                    WaitEvent::Answer(answer),
                    ready_tenant,
                    cx,
                )
            }
            (
                Some(InitState::AwaitingLink {
                    context,
                    pending,
                    wait,
                }),
                InitEvent::Due,
            ) => poll_wait(context.clone(), pending.clone(), *wait, WaitEvent::Due, None, cx),
            (
                Some(InitState::Exporting {
                    context,
                    pending,
                    tenant,
                }),
                InitEvent::ConfigExported(result),
            ) => {
                let exported = result.map_err(|error| init_error(error, GetDeploymentConfigYamlError::is_session_expired))?;
                let is_cloud = context.server == CLOUD_URL;
                let contents = crate::init::render_config(
                    &exported,
                    &tenant.id,
                    (!is_cloud).then_some(context.server.as_str()),
                )
                .map_err(|error| InitError::Render(error.to_string()))?;
                Ok(Next::new(
                    Some(InitState::Writing {
                        context: context.clone(),
                        pending: pending.clone(),
                        tenant: tenant.clone(),
                        contents: contents.clone(),
                    }),
                    vec![InitEffect::WriteConfig {
                        config_path: context.config_path.clone(),
                        contents,
                    }],
                ))
            }
            (
                Some(InitState::Writing { context, .. }),
                InitEvent::Written(result),
            ) => {
                result.map_err(InitError::File)?;
                Ok(Next::new(
                    Some(InitState::Done),
                    vec![InitEffect::RemovePending {
                        path: context.pending_path.clone(),
                    }],
                ))
            }
            _ => Err(InitError::Invalid("unexpected init event")),
        }
    }
}

mttx_machine::transitions! {
    Init {
        _ : Begin => CheckingPath,
        CheckingPath : PathsChecked => ReadingHealth,
        CheckingPath : PathsChecked => CheckingCreator,
        CheckingPath : PathsChecked => Done,
        ReadingHealth : HealthChecked => CheckingCreator,
        CheckingCreator : SessionChecked => SigningIn,
        CheckingCreator : SessionChecked => AskingName,
        CheckingCreator : SessionChecked => Reserving,
        CheckingCreator : SessionChecked => WrongIdentity,
        CheckingCreator : SessionChecked => Creating,
        SigningIn : SignIn => SigningIn,
        SigningIn : SignIn => AskingName,
        SigningIn : SignIn => Reserving,
        SigningIn : SignIn => WrongIdentity,
        SigningIn : SignIn => Creating,
        WrongIdentity : Continue => SigningIn,
        AskingName : NameEntered => AskingName,
        AskingName : NameEntered => Reserving,
        Reserving : PendingWritten => Creating,
        Creating : TenantCreated => Exporting,
        Creating : TenantCreated => AwaitingLink,
        AwaitingLink : Polled => AwaitingLink,
        AwaitingLink : Polled => Exporting,
        AwaitingLink : Due => AwaitingLink,
        AwaitingLink : Due => Creating,
        Exporting : ConfigExported => Writing,
        Writing : Written => Done,
    }
}
