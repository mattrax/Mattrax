use std::path::PathBuf;

use mttx_api::{
    CommonError, CreateTenantError, CreateTenantResponse, GetDeploymentConfigYamlError, Health,
    HealthStatus, ServicesState,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{Email, TenantId};
use mttx_machine::{Cx, Kind, Machine, Next};

use crate::client::CLOUD_URL;
use crate::error::CallError;
use crate::init::{
    AdministratorBy, Genesis, GenesisAdministrator, GenesisProvider, genesis_config, render_config,
};

#[derive(Clone, Debug)]
pub struct InitContext {
    pub config_path: PathBuf,
    pub server: String,
    pub name: Option<String>,
    pub key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InitError {
    Invalid(&'static str),
    Failed(String),
}

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for InitError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalKey {
    pub name: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Creator {
    Key { id: String },
    Services { server_key: String },
}

#[derive(Clone, Debug)]
pub struct Plan {
    context: InitContext,
    creator: Creator,
    mattrax: bool,
}

#[derive(Clone, Debug)]
pub struct GenesisAnswer {
    pub provider: GenesisProvider,
    pub by: AdministratorBy,
    pub administrator: String,
}

#[derive(Clone, Kind)]
pub enum InitState {
    Inspecting {
        context: InitContext,
    },
    ReadingHealth {
        context: InitContext,
        keys: Vec<LocalKey>,
        account: bool,
    },
    SigningInAccount {
        plan: Plan,
    },
    AskingName {
        plan: Plan,
    },
    AskingGenesis {
        plan: Plan,
        name: String,
    },
    Granting {
        context: InitContext,
        tenant_id: TenantId,
        name: String,
        genesis: Option<Genesis>,
    },
    Creating {
        context: InitContext,
    },
    SigningIn {
        context: InitContext,
        tenant_id: TenantId,
    },
    Exporting {
        context: InitContext,
        tenant_id: TenantId,
    },
    Writing,
    Done,
}

#[allow(clippy::large_enum_variant)]
#[derive(Kind)]
pub enum InitEvent {
    Begin {
        context: InitContext,
    },
    Inspected {
        config_exists: bool,
        keys: Vec<LocalKey>,
        account: bool,
    },
    HealthChecked(Result<Health, CallError<CommonError>>),
    AccountSignedIn(Result<(), String>),
    NameEntered(String),
    GenesisEntered(GenesisAnswer),
    Granted(Result<String, String>),
    TenantCreated(Result<CreateTenantResponse, CallError<CreateTenantError>>),
    SignedIn(Result<(), String>),
    ConfigExported(Result<String, CallError<GetDeploymentConfigYamlError>>),
    Written(Result<(), String>),
}

#[derive(Clone, Debug)]
pub enum InitEffect {
    Inspect {
        config_path: PathBuf,
    },
    CheckHealth {
        server: String,
    },
    SignInAccount,
    PromptName,
    PromptGenesis {
        mattrax: bool,
        problem: Option<String>,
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
}

pub struct Init;

fn failed<T>(message: impl Into<String>) -> Result<T, InitError> {
    Err(InitError::Failed(message.into()))
}

fn generate_id(cx: &Cx<'_>) -> TenantId {
    let millis = u64::try_from(cx.now.unix_timestamp_nanos() / 1_000_000).unwrap_or(0);
    let mut random = [0u8; 16];
    cx.entropy.fill_bytes(&mut random[6..]);
    let ulid = ulid::Ulid::from_parts(millis, u128::from_be_bytes(random));
    TenantId::parse(format!("tnt_{ulid}")).unwrap_or_else(|_| {
        TenantId::parse("tnt_00000000000000000000000000").expect("constant ULID is valid")
    })
}

fn choose_creator(
    context: &InitContext,
    keys: &[LocalKey],
    health: &Health,
) -> Result<Creator, InitError> {
    let key = |key: &LocalKey| Creator::Key { id: key.id.clone() };
    if let Some(name) = &context.key {
        return match keys.iter().find(|key| &key.name == name) {
            Some(found) => Ok(key(found)),
            None => failed(format!(
                "there is no creator key named '{name}' on this machine; run `mttx creator-key list`"
            )),
        };
    }
    match keys {
        [only] => Ok(key(only)),
        [] => match &health.services.key_id {
            Some(server_key) if health.tenant_creation.services => Ok(Creator::Services {
                server_key: server_key.clone(),
            }),
            _ => failed(format!(
                "{} doesn't let Mattrax accounts create tenants, and this machine has no creator key. Make one with `mttx creator-key create` and ask the server's operator to add it to MATTRAX_TENANT_CREATORS",
                context.server
            )),
        },
        several => failed(format!(
            "this machine has several creator keys; choose one with --key <name>: {}",
            several
                .iter()
                .map(|key| key.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn named(plan: &Plan, name: String, cx: &Cx<'_>) -> Next<Init> {
    match &plan.creator {
        Creator::Key { .. } => asking_genesis(plan, name, None),
        Creator::Services { server_key } => {
            let tenant_id = generate_id(cx);
            Next::new(
                Some(InitState::Granting {
                    context: plan.context.clone(),
                    tenant_id: tenant_id.clone(),
                    name,
                    genesis: None,
                }),
                vec![InitEffect::RequestServicesGrant {
                    server_key: server_key.clone(),
                    tenant_id,
                }],
            )
        }
    }
}

fn asking_genesis(plan: &Plan, name: String, problem: Option<String>) -> Next<Init> {
    Next::new(
        Some(InitState::AskingGenesis {
            plan: plan.clone(),
            name,
        }),
        vec![InitEffect::PromptGenesis {
            mattrax: plan.mattrax,
            problem,
        }],
    )
}

fn asking_name(plan: &Plan) -> Next<Init> {
    Next::new(
        Some(InitState::AskingName { plan: plan.clone() }),
        vec![InitEffect::PromptName],
    )
}

fn named_or_asked(plan: &Plan, cx: &Cx<'_>) -> Next<Init> {
    match plan
        .context
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => named(plan, name.to_owned(), cx),
        None => asking_name(plan),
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

fn create_error(server: &str, error: CallError<CreateTenantError>) -> InitError {
    let CallError::Api(failure) = &error else {
        return InitError::Failed(error.to_string());
    };
    InitError::Failed(match &failure.error {
        CreateTenantError::TenantCreationOff { .. } => format!(
            "tenant creation is off on {server}. Its operator turns it on by setting MATTRAX_TENANT_CREATORS to a key from `mttx creator-key create`, to `services` (every Mattrax account may create tenants), or to `mattrax:email=<address>` (one Mattrax account may)"
        ),
        CreateTenantError::InvalidGrant { detail } => {
            format!("{server} refused the creation grant: {detail}")
        }
        CreateTenantError::CreatorNotAllowed { detail } => {
            format!("{server} refused to create the tenant: {detail}")
        }
        CreateTenantError::InvalidConfig { issues, .. } => format!(
            "{server} refused the genesis configuration: {}",
            issues
                .iter()
                .map(|issue| format!("{} ({})", issue.message, issue.code))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        _ => error.to_string(),
    })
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
                Some(InitState::Inspecting {
                    context: context.clone(),
                }),
                vec![InitEffect::Inspect {
                    config_path: context.config_path,
                }],
            )),
            (None, _) => Err(InitError::Invalid("init has not started")),
            (Some(InitState::Done), _) => Err(InitError::Invalid("init has finished")),
            (
                Some(InitState::Inspecting { context }),
                InitEvent::Inspected {
                    config_exists,
                    keys,
                    account,
                },
            ) => {
                if config_exists {
                    return failed(format!(
                        "a configuration already exists at '{}'; run `mttx validate` to check it",
                        context.config_path.display()
                    ));
                }
                Ok(Next::new(
                    Some(InitState::ReadingHealth {
                        context: context.clone(),
                        keys,
                        account,
                    }),
                    vec![InitEffect::CheckHealth {
                        server: context.server.clone(),
                    }],
                ))
            }
            (
                Some(InitState::ReadingHealth {
                    context,
                    keys,
                    account,
                }),
                InitEvent::HealthChecked(result),
            ) => {
                let health = result.map_err(|error| InitError::Failed(error.to_string()))?;
                if health.storage != HealthStatus::Ok || health.depot != HealthStatus::Ok {
                    return failed(format!(
                        "server '{}' is not healthy (storage: {:?}, database: {:?})",
                        context.server, health.storage, health.depot
                    ));
                }
                let plan = Plan {
                    context: context.clone(),
                    creator: choose_creator(context, keys, &health)?,
                    mattrax: health.services.state != ServicesState::Off,
                };
                if matches!(plan.creator, Creator::Services { .. }) && !account {
                    return Ok(Next::new(
                        Some(InitState::SigningInAccount { plan }),
                        vec![InitEffect::SignInAccount],
                    ));
                }
                Ok(named_or_asked(&plan, cx))
            }
            (Some(InitState::SigningInAccount { plan }), InitEvent::AccountSignedIn(result)) => {
                result.map_err(InitError::Failed)?;
                Ok(named_or_asked(plan, cx))
            }
            (Some(InitState::AskingName { plan }), InitEvent::NameEntered(raw)) => {
                match raw.trim() {
                    "" => Ok(asking_name(plan)),
                    name => Ok(named(plan, name.to_owned(), cx)),
                }
            }
            (Some(InitState::AskingGenesis { plan, name }), InitEvent::GenesisEntered(answer)) => {
                let Creator::Key { id } = &plan.creator else {
                    return Err(InitError::Invalid("only a creator key sends a genesis"));
                };
                match parse_genesis(answer, plan.mattrax) {
                    Ok(genesis) => {
                        let tenant_id = generate_id(cx);
                        Ok(Next::new(
                            Some(InitState::Granting {
                                context: plan.context.clone(),
                                tenant_id: tenant_id.clone(),
                                name: name.clone(),
                                genesis: Some(genesis),
                            }),
                            vec![InitEffect::SignKeyGrant {
                                key_id: id.clone(),
                                server: plan.context.server.clone(),
                                tenant_id,
                            }],
                        ))
                    }
                    Err(problem) => Ok(asking_genesis(plan, name.clone(), Some(problem))),
                }
            }
            (
                Some(InitState::Granting {
                    context,
                    tenant_id,
                    name,
                    genesis,
                }),
                InitEvent::Granted(result),
            ) => {
                let grant = result.map_err(InitError::Failed)?;
                let config = genesis
                    .as_ref()
                    .map(|genesis| genesis_config(tenant_id, name, genesis).map(Box::new))
                    .transpose()
                    .map_err(|error| InitError::Failed(error.to_string()))?;
                Ok(Next::new(
                    Some(InitState::Creating {
                        context: context.clone(),
                    }),
                    vec![InitEffect::CreateTenant {
                        server: context.server.clone(),
                        tenant_id: tenant_id.clone(),
                        name: name.clone(),
                        grant,
                        config,
                    }],
                ))
            }
            (Some(InitState::Creating { context }), InitEvent::TenantCreated(result)) => {
                let tenant_id = result
                    .map_err(|error| create_error(&context.server, error))?
                    .tenant
                    .id;
                Ok(Next::new(
                    Some(InitState::SigningIn {
                        context: context.clone(),
                        tenant_id: tenant_id.clone(),
                    }),
                    vec![InitEffect::SignInToTenant {
                        server: context.server.clone(),
                        tenant_id,
                    }],
                ))
            }
            (Some(InitState::SigningIn { context, tenant_id }), InitEvent::SignedIn(result)) => {
                result.map_err(|message| {
                    InitError::Failed(format!(
                        "created the tenant, but signing in to it failed: {message}"
                    ))
                })?;
                Ok(Next::new(
                    Some(InitState::Exporting {
                        context: context.clone(),
                        tenant_id: tenant_id.clone(),
                    }),
                    vec![InitEffect::ExportConfig {
                        server: context.server.clone(),
                        tenant_id: tenant_id.clone(),
                    }],
                ))
            }
            (
                Some(InitState::Exporting { context, tenant_id }),
                InitEvent::ConfigExported(result),
            ) => {
                let exported = result.map_err(|error| InitError::Failed(error.to_string()))?;
                let server = (context.server != CLOUD_URL).then_some(context.server.as_str());
                let contents = render_config(&exported, tenant_id, server)
                    .map_err(|error| InitError::Failed(error.to_string()))?;
                Ok(Next::new(
                    Some(InitState::Writing),
                    vec![InitEffect::WriteConfig {
                        config_path: context.config_path.clone(),
                        contents,
                    }],
                ))
            }
            (Some(InitState::Writing), InitEvent::Written(result)) => {
                result.map_err(InitError::Failed)?;
                Ok(Next::new(Some(InitState::Done), vec![]))
            }
            _ => Err(InitError::Invalid("unexpected init event")),
        }
    }
}

mttx_machine::transitions! {
    Init {
        _ : Begin => Inspecting,
        Inspecting : Inspected => ReadingHealth,
        ReadingHealth : HealthChecked => SigningInAccount,
        ReadingHealth : HealthChecked => AskingName,
        ReadingHealth : HealthChecked => AskingGenesis,
        ReadingHealth : HealthChecked => Granting,
        SigningInAccount : AccountSignedIn => AskingName,
        SigningInAccount : AccountSignedIn => Granting,
        AskingName : NameEntered => AskingName,
        AskingName : NameEntered => AskingGenesis,
        AskingName : NameEntered => Granting,
        AskingGenesis : GenesisEntered => AskingGenesis,
        AskingGenesis : GenesisEntered => Granting,
        Granting : Granted => Creating,
        Creating : TenantCreated => SigningIn,
        SigningIn : SignedIn => Exporting,
        Exporting : ConfigExported => Writing,
        Writing : Written => Done,
    }
}
