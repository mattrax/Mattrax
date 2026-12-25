use std::path::PathBuf;

use mttx_api::{
    CommonError, CreateTenantError, CreateTenantResponse, GetDeploymentConfigYamlError, Health,
    HealthStatus, ServicesState, TenantCreation,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{Email, Tenant, TenantId};
use mttx_machine::{Cx, Kind, Machine, Next};

use crate::client::CLOUD_URL;
use crate::error::CallError;
use crate::init::{
    AdministratorBy, Genesis, GenesisAdministrator, GenesisProvider, PendingCreator, PendingInit,
    genesis_config,
};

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
    ConfigExists,
    /// Nobody this machine can act as may create tenants on the server.
    CreationOff(String),
    Unhealthy(String),
    File(String),
    Render(String),
    /// No grant could be had, or the server refused it.
    Grant(String),
    /// Another creator already holds the pending tenant ID.
    TenantIdTaken,
    /// Signing in to the new tenant failed.
    SignIn(String),
}

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Api(message)
            | Self::CreationOff(message)
            | Self::Unhealthy(message)
            | Self::File(message)
            | Self::Render(message)
            | Self::Grant(message) => f.write_str(message),
            Self::ConfigExists => f.write_str("a configuration already exists"),
            Self::TenantIdTaken => f.write_str(
                "another creator already created the tenant this run started; create it as the same creator, or run `mttx init --abandon`",
            ),
            Self::SignIn(message) => write!(
                f,
                "created the tenant, but signing in to it failed: {message}"
            ),
        }
    }
}

impl std::error::Error for InitError {}

/// What the server said about creating tenants.
#[derive(Clone, Debug)]
pub struct Facts {
    pub creation: TenantCreation,
    /// Whether Cloud Services is on at the server, so tenants can name `mattrax`.
    pub mattrax: bool,
    /// The server key's ID, which Cloud Services grants are requested for.
    pub server_key: Option<String>,
    /// Whether the server is connected to Cloud Services and waits to be claimed.
    pub unclaimed: bool,
}

/// Why no creation grant was had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrantFailure {
    /// Cloud Services refused the Mattrax account (`403 not_allowed`), with its reason.
    NotAllowed(String),
    Failed(String),
}

/// The person's answers for a key grant's genesis configuration.
#[derive(Clone, Debug)]
pub struct GenesisAnswer {
    pub provider: GenesisProvider,
    pub by: AdministratorBy,
    pub administrator: String,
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
    FindingKey {
        context: InitContext,
        pending: Option<PendingInit>,
        facts: Facts,
    },
    CheckingAccount {
        context: InitContext,
        pending: Option<PendingInit>,
        facts: Facts,
    },
    SigningInAccount {
        context: InitContext,
        pending: Option<PendingInit>,
        facts: Facts,
    },
    AskingName {
        context: InitContext,
        creator: PendingCreator,
        facts: Facts,
    },
    AskingGenesis {
        context: InitContext,
        name: String,
        creator: PendingCreator,
        facts: Facts,
    },
    Reserving {
        context: InitContext,
        pending: PendingInit,
        facts: Facts,
    },
    Granting {
        context: InitContext,
        pending: PendingInit,
        facts: Facts,
    },
    Creating {
        context: InitContext,
        pending: PendingInit,
    },
    SigningIn {
        context: InitContext,
        pending: PendingInit,
        tenant: Tenant,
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
    Begin {
        context: InitContext,
    },
    PathsChecked {
        config_exists: bool,
        config_tenant: Option<TenantId>,
        pending: Option<PendingInit>,
    },
    HealthChecked(Result<Health, CallError<CommonError>>),
    /// The IDs of the creator keys on this machine.
    KeysListed(Result<Vec<String>, String>),
    /// Whether the Mattrax account is signed in.
    AccountChecked(bool),
    AccountSignedIn(Result<(), String>),
    NameEntered(String),
    GenesisEntered(GenesisAnswer),
    PendingWritten(Result<(), String>),
    Granted(Result<String, GrantFailure>),
    TenantCreated(Result<CreateTenantResponse, CallError<CreateTenantError>>),
    SignedIn(Result<(), String>),
    ConfigExported(Result<String, CallError<GetDeploymentConfigYamlError>>),
    Written(Result<(), String>),
}

#[derive(Clone, Debug)]
pub enum InitEffect {
    CheckPath {
        config_path: PathBuf,
        pending_path: PathBuf,
    },
    CheckHealth {
        server: String,
    },
    ListCreatorKeys,
    CheckAccount,
    SignInAccount,
    PromptName,
    /// Ask for the genesis provider and first administrator. `mattrax` says
    /// whether Mattrax SSO can be chosen; `problem` is why the last answer
    /// was refused.
    PromptGenesis {
        mattrax: bool,
        problem: Option<String>,
    },
    WritePending {
        path: PathBuf,
        pending: PendingInit,
    },
    RemovePending {
        path: PathBuf,
    },
    SignKeyGrant {
        key_id: String,
        server: String,
        tenant_id: TenantId,
    },
    RequestServicesGrant {
        server_key: String,
        tenant_id: TenantId,
    },
    CreateTenant {
        server: String,
        tenant_id: TenantId,
        name: String,
        grant: String,
        config: Option<Box<ResolvedConfig>>,
    },
    SignInToTenant {
        server: String,
        tenant_id: TenantId,
    },
    ExportConfig {
        server: String,
        tenant_id: TenantId,
    },
    WriteConfig {
        config_path: PathBuf,
        contents: String,
    },
    ReportAlreadyDone {
        config_path: PathBuf,
        tenant_id: TenantId,
    },
}

pub struct Init;

fn generate_id(cx: &Cx<'_>) -> TenantId {
    let millis = u64::try_from(cx.now.unix_timestamp_nanos() / 1_000_000).unwrap_or(0);
    let mut random = [0u8; 16];
    cx.entropy.fill_bytes(&mut random[6..]);
    let ulid = ulid::Ulid::from_parts(millis, u128::from_be_bytes(random));
    TenantId::parse(format!("tnt_{ulid}")).unwrap_or_else(|_| {
        TenantId::parse("tnt_00000000000000000000000000").expect("constant ULID is valid")
    })
}

fn creation_off(server: &str) -> InitError {
    InitError::CreationOff(format!(
        "tenant creation is off on {server} (MATTRAX_TENANT_CREATORS=none). Its operator turns it on by setting MATTRAX_TENANT_CREATORS to `services` (the default with Cloud Services on), which lets Mattrax accounts create tenants, or to a key from `mttx creator-key create`"
    ))
}

fn grant_effect(
    context: &InitContext,
    pending: &PendingInit,
    facts: &Facts,
) -> Result<InitEffect, InitError> {
    match &pending.creator {
        PendingCreator::Key { id } => Ok(InitEffect::SignKeyGrant {
            key_id: id.clone(),
            server: context.server.clone(),
            tenant_id: pending.tenant_id.clone(),
        }),
        PendingCreator::Services => match &facts.server_key {
            Some(server_key) => Ok(InitEffect::RequestServicesGrant {
                server_key: server_key.clone(),
                tenant_id: pending.tenant_id.clone(),
            }),
            None => Err(InitError::CreationOff(format!(
                "{} has Cloud Services off, so Mattrax accounts can't create tenants on it",
                context.server
            ))),
        },
    }
}

fn granting(
    context: &InitContext,
    pending: PendingInit,
    facts: &Facts,
) -> Result<Next<Init>, InitError> {
    let effect = grant_effect(context, &pending, facts)?;
    Ok(Next::new(
        Some(InitState::Granting {
            context: context.clone(),
            pending,
            facts: facts.clone(),
        }),
        vec![effect],
    ))
}

fn reserving(
    context: &InitContext,
    name: String,
    creator: PendingCreator,
    genesis: Option<Genesis>,
    facts: &Facts,
    cx: &Cx<'_>,
) -> Next<Init> {
    let pending = PendingInit {
        server: context.server.clone(),
        name,
        tenant_id: generate_id(cx),
        creator,
        genesis,
    };
    Next::new(
        Some(InitState::Reserving {
            context: context.clone(),
            pending: pending.clone(),
            facts: facts.clone(),
        }),
        vec![InitEffect::WritePending {
            path: context.pending_path.clone(),
            pending,
        }],
    )
}

fn asking_genesis(
    context: &InitContext,
    name: String,
    creator: PendingCreator,
    facts: &Facts,
    problem: Option<String>,
) -> Next<Init> {
    Next::new(
        Some(InitState::AskingGenesis {
            context: context.clone(),
            name,
            creator,
            facts: facts.clone(),
        }),
        vec![InitEffect::PromptGenesis {
            mattrax: facts.mattrax,
            problem,
        }],
    )
}

fn named(
    context: &InitContext,
    name: String,
    creator: PendingCreator,
    facts: &Facts,
    cx: &Cx<'_>,
) -> Next<Init> {
    match creator {
        PendingCreator::Key { .. } => asking_genesis(context, name, creator, facts, None),
        PendingCreator::Services => reserving(context, name, creator, None, facts, cx),
    }
}

/// Continues once the creator is known: a pending tenant goes on to its
/// grant; a new one needs its name, and with a creator key its genesis.
fn with_creator(
    context: &InitContext,
    pending: Option<PendingInit>,
    creator: PendingCreator,
    facts: &Facts,
    cx: &Cx<'_>,
) -> Result<Next<Init>, InitError> {
    if let Some(pending) = pending {
        return granting(context, pending, facts);
    }
    match context
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => Ok(named(context, name.to_owned(), creator, facts, cx)),
        None => Ok(Next::new(
            Some(InitState::AskingName {
                context: context.clone(),
                creator,
                facts: facts.clone(),
            }),
            vec![InitEffect::PromptName],
        )),
    }
}

fn checking_account(
    context: &InitContext,
    pending: Option<PendingInit>,
    facts: &Facts,
) -> Next<Init> {
    Next::new(
        Some(InitState::CheckingAccount {
            context: context.clone(),
            pending,
            facts: facts.clone(),
        }),
        vec![InitEffect::CheckAccount],
    )
}

fn after_health(
    context: &InitContext,
    pending: Option<PendingInit>,
    facts: Facts,
) -> Result<Next<Init>, InitError> {
    let finding = |pending| {
        Next::new(
            Some(InitState::FindingKey {
                context: context.clone(),
                pending,
                facts: facts.clone(),
            }),
            vec![InitEffect::ListCreatorKeys],
        )
    };
    match pending.as_ref().map(|pending| &pending.creator) {
        Some(PendingCreator::Key { id }) => {
            if facts.creation.keys.contains(id) {
                Ok(finding(pending))
            } else {
                Err(InitError::CreationOff(format!(
                    "{} no longer trusts the creator key {id} that started this tenant; run `mttx init --abandon` to start again",
                    context.server
                )))
            }
        }
        Some(PendingCreator::Services) => {
            if facts.creation.services {
                Ok(checking_account(context, pending, &facts))
            } else {
                Err(InitError::CreationOff(format!(
                    "{} no longer lets Mattrax accounts create tenants; run `mttx init --abandon` to start again",
                    context.server
                )))
            }
        }
        None if !facts.creation.keys.is_empty() => Ok(finding(None)),
        None if facts.creation.services => Ok(checking_account(context, None, &facts)),
        None => Err(creation_off(&context.server)),
    }
}

fn parse_genesis(answer: GenesisAnswer, mattrax: bool) -> Result<Genesis, String> {
    let value = answer.administrator.trim();
    let administrator = match answer.by {
        AdministratorBy::Email => GenesisAdministrator::Email {
            email: Email::parse(value).map_err(|_| format!("'{value}' is not an email address"))?,
        },
        AdministratorBy::Subject if value.is_empty() => {
            return Err("the subject is empty".to_owned());
        }
        AdministratorBy::Subject if value.chars().any(char::is_control) => {
            return Err("the subject can't contain control characters".to_owned());
        }
        AdministratorBy::Subject => GenesisAdministrator::Subject {
            subject: value.to_owned(),
        },
    };
    let provider = match answer.provider {
        GenesisProvider::Mattrax if !mattrax => {
            return Err(
                "Mattrax SSO isn't available because Cloud Services is off on this server"
                    .to_owned(),
            );
        }
        GenesisProvider::Mattrax => GenesisProvider::Mattrax,
        GenesisProvider::Oidc { issuer, client_id } => {
            let issuer = issuer.trim().trim_end_matches('/').to_owned();
            let client_id = client_id.trim().to_owned();
            match url::Url::parse(&issuer) {
                Ok(url) if url.scheme() == "https" => {}
                _ => return Err(format!("'{issuer}' is not an https issuer URL")),
            }
            if client_id.is_empty() {
                return Err("the client ID is empty".to_owned());
            }
            GenesisProvider::Oidc { issuer, client_id }
        }
    };
    Ok(Genesis {
        provider,
        administrator,
    })
}

fn grant_failure(server: &str, facts: &Facts, failure: GrantFailure) -> InitError {
    match failure {
        GrantFailure::NotAllowed(_) if facts.unclaimed => InitError::Grant(format!(
            "{server} is self-hosted and nobody has claimed it on Mattrax Cloud Services yet, so Mattrax accounts can't create tenants on it. The server prints a claim URL (https://mattrax.app/services/claim?code=...) in its logs; open it while signed in to your Mattrax account to claim the server, then run `mttx init` again. After that, only the account that claimed it, or an account that can create tenants in one of its tenants, can create tenants there"
        )),
        GrantFailure::NotAllowed(message) | GrantFailure::Failed(message) => {
            InitError::Grant(message)
        }
    }
}

fn create_error(server: &str, error: CallError<CreateTenantError>) -> InitError {
    let CallError::Api(failure) = &error else {
        return InitError::Api(error.to_string());
    };
    match &failure.error {
        CreateTenantError::TenantIdTaken { .. } => InitError::TenantIdTaken,
        CreateTenantError::TenantCreationOff { .. } => creation_off(server),
        CreateTenantError::InvalidGrant { detail } => {
            InitError::Grant(format!("{server} refused the creation grant: {detail}"))
        }
        CreateTenantError::InvalidConfig { issues, .. } => InitError::Api(format!(
            "{server} refused the genesis configuration: {}",
            issues
                .iter()
                .map(|issue| format!("{} ({})", issue.message, issue.code))
                .collect::<Vec<_>>()
                .join("; ")
        )),
        _ => InitError::Api(error.to_string()),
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
                Ok(Next::new(
                    Some(InitState::ReadingHealth {
                        context: context.clone(),
                        pending,
                    }),
                    vec![InitEffect::CheckHealth {
                        server: context.server.clone(),
                    }],
                ))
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
                let facts = Facts {
                    creation: health.tenant_creation,
                    mattrax: health.services.state != ServicesState::Off,
                    server_key: health.services.key_id,
                    unclaimed: health.services.state == ServicesState::Connected
                        && health.services.unclaimed,
                };
                after_health(context, pending.clone(), facts)
            }
            (
                Some(InitState::FindingKey {
                    context,
                    pending,
                    facts,
                }),
                InitEvent::KeysListed(result),
            ) => {
                let local = result.map_err(InitError::File)?;
                if let Some(pending) = pending {
                    let PendingCreator::Key { id } = &pending.creator else {
                        return Err(InitError::Invalid("a services creator needs no key"));
                    };
                    if !local.contains(id) {
                        return Err(InitError::CreationOff(format!(
                            "the creator key {id} that started this tenant isn't on this machine; run `mttx creator-key list`, or `mttx init --abandon` to start again"
                        )));
                    }
                    return granting(context, pending.clone(), facts);
                }
                match local.iter().find(|id| facts.creation.keys.contains(id)) {
                    Some(id) => with_creator(
                        context,
                        None,
                        PendingCreator::Key { id: id.clone() },
                        facts,
                        cx,
                    ),
                    None if facts.creation.services => Ok(checking_account(context, None, facts)),
                    None => Err(InitError::CreationOff(format!(
                        "{} only lets its creator keys create tenants ({}), and none of them is on this machine; run `mttx creator-key list`",
                        context.server,
                        facts.creation.keys.join(", ")
                    ))),
                }
            }
            (
                Some(InitState::CheckingAccount {
                    context,
                    pending,
                    facts,
                }),
                InitEvent::AccountChecked(signed_in),
            ) => {
                if signed_in {
                    with_creator(
                        context,
                        pending.clone(),
                        PendingCreator::Services,
                        facts,
                        cx,
                    )
                } else {
                    Ok(Next::new(
                        Some(InitState::SigningInAccount {
                            context: context.clone(),
                            pending: pending.clone(),
                            facts: facts.clone(),
                        }),
                        vec![InitEffect::SignInAccount],
                    ))
                }
            }
            (
                Some(InitState::SigningInAccount {
                    context,
                    pending,
                    facts,
                }),
                InitEvent::AccountSignedIn(result),
            ) => {
                result.map_err(InitError::Grant)?;
                with_creator(
                    context,
                    pending.clone(),
                    PendingCreator::Services,
                    facts,
                    cx,
                )
            }
            (
                Some(InitState::AskingName {
                    context,
                    creator,
                    facts,
                }),
                InitEvent::NameEntered(raw),
            ) => {
                let name = raw.trim().to_owned();
                if name.is_empty() {
                    return Ok(Next::new(
                        Some(InitState::AskingName {
                            context: context.clone(),
                            creator: creator.clone(),
                            facts: facts.clone(),
                        }),
                        vec![InitEffect::PromptName],
                    ));
                }
                Ok(named(context, name, creator.clone(), facts, cx))
            }
            (
                Some(InitState::AskingGenesis {
                    context,
                    name,
                    creator,
                    facts,
                }),
                InitEvent::GenesisEntered(answer),
            ) => match parse_genesis(answer, facts.mattrax) {
                Ok(genesis) => Ok(reserving(
                    context,
                    name.clone(),
                    creator.clone(),
                    Some(genesis),
                    facts,
                    cx,
                )),
                Err(problem) => Ok(asking_genesis(
                    context,
                    name.clone(),
                    creator.clone(),
                    facts,
                    Some(problem),
                )),
            },
            (
                Some(InitState::Reserving {
                    context,
                    pending,
                    facts,
                }),
                InitEvent::PendingWritten(result),
            ) => {
                result.map_err(InitError::File)?;
                granting(context, pending.clone(), facts)
            }
            (
                Some(InitState::Granting {
                    context,
                    pending,
                    facts,
                }),
                InitEvent::Granted(result),
            ) => {
                let grant =
                    result.map_err(|failure| grant_failure(&context.server, facts, failure))?;
                let config = match &pending.genesis {
                    Some(genesis) => Some(Box::new(
                        genesis_config(&pending.tenant_id, &pending.name, genesis)
                            .map_err(|error| InitError::Render(error.to_string()))?,
                    )),
                    None => None,
                };
                Ok(Next::new(
                    Some(InitState::Creating {
                        context: context.clone(),
                        pending: pending.clone(),
                    }),
                    vec![InitEffect::CreateTenant {
                        server: context.server.clone(),
                        tenant_id: pending.tenant_id.clone(),
                        name: pending.name.clone(),
                        grant,
                        config,
                    }],
                ))
            }
            (Some(InitState::Creating { context, pending }), InitEvent::TenantCreated(result)) => {
                let tenant = result
                    .map_err(|error| create_error(&context.server, error))?
                    .tenant;
                Ok(Next::new(
                    Some(InitState::SigningIn {
                        context: context.clone(),
                        pending: pending.clone(),
                        tenant: tenant.clone(),
                    }),
                    vec![InitEffect::SignInToTenant {
                        server: context.server.clone(),
                        tenant_id: tenant.id,
                    }],
                ))
            }
            (
                Some(InitState::SigningIn {
                    context,
                    pending,
                    tenant,
                }),
                InitEvent::SignedIn(result),
            ) => {
                result.map_err(InitError::SignIn)?;
                Ok(Next::new(
                    Some(InitState::Exporting {
                        context: context.clone(),
                        pending: pending.clone(),
                        tenant: tenant.clone(),
                    }),
                    vec![InitEffect::ExportConfig {
                        server: context.server.clone(),
                        tenant_id: tenant.id.clone(),
                    }],
                ))
            }
            (
                Some(InitState::Exporting {
                    context,
                    pending,
                    tenant,
                }),
                InitEvent::ConfigExported(result),
            ) => {
                let exported = result.map_err(|error| InitError::Api(error.to_string()))?;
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
            (Some(InitState::Writing { context, .. }), InitEvent::Written(result)) => {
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
        CheckingPath : PathsChecked => Done,
        ReadingHealth : HealthChecked => FindingKey,
        ReadingHealth : HealthChecked => CheckingAccount,
        FindingKey : KeysListed => Granting,
        FindingKey : KeysListed => AskingName,
        FindingKey : KeysListed => AskingGenesis,
        FindingKey : KeysListed => CheckingAccount,
        CheckingAccount : AccountChecked => SigningInAccount,
        CheckingAccount : AccountChecked => Granting,
        CheckingAccount : AccountChecked => AskingName,
        CheckingAccount : AccountChecked => Reserving,
        SigningInAccount : AccountSignedIn => Granting,
        SigningInAccount : AccountSignedIn => AskingName,
        SigningInAccount : AccountSignedIn => Reserving,
        AskingName : NameEntered => AskingName,
        AskingName : NameEntered => AskingGenesis,
        AskingName : NameEntered => Reserving,
        AskingGenesis : GenesisEntered => AskingGenesis,
        AskingGenesis : GenesisEntered => Reserving,
        Reserving : PendingWritten => Granting,
        Granting : Granted => Creating,
        Creating : TenantCreated => SigningIn,
        SigningIn : SignedIn => Exporting,
        Exporting : ConfigExported => Writing,
        Writing : Written => Done,
    }
}
