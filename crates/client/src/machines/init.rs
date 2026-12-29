use std::path::PathBuf;

use mttx_api::{
    CommonError, CreateTenantError, GetDeploymentConfigError, Health, HealthStatus, ServicesState,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{DeploymentId, Email, Tenant, TenantId};
use mttx_machine::{Cx, Kind, Machine, Next};

use crate::error::CallError;
use crate::init::{
    AdministratorBy, Genesis, GenesisAdministrator, GenesisProvider, genesis_config, render_config,
};
use crate::setup_secret::{SETUP_SECRET_ENV, SetupSecret};

#[derive(Clone, Debug)]
pub struct InitContext {
    pub config_path: PathBuf,
    pub server: String,
    /// Whether `server` is Mattrax Cloud, whose tenants need no `server` in their configuration.
    pub hosted: bool,
    pub name: Option<String>,
    /// From `--secret` or `MATTRAX_SETUP_SECRET`.
    pub secret: Option<SetupSecret>,
    /// Whether a setup secret may be asked for when none was given.
    pub interactive: bool,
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
pub enum Creator {
    Secret(SetupSecret),
    Services { server_key: String },
}

/// What `POST /tenants` carries to prove the caller may create the tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreationCredential {
    Grant(String),
    Secret(SetupSecret),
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
#[cfg_attr(test, derive(Debug))]
pub enum InitState {
    Inspecting {
        context: InitContext,
    },
    ReadingHealth {
        context: InitContext,
        account: bool,
    },
    AskingSecret {
        context: InitContext,
        mattrax: bool,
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
    },
    Creating {
        context: InitContext,
        tenant_id: TenantId,
    },
    SigningIn {
        context: InitContext,
        tenant_id: TenantId,
        deployment: DeploymentId,
    },
    Exporting {
        context: InitContext,
        tenant_id: TenantId,
        deployment: DeploymentId,
    },
    Writing,
    Done,
}

#[allow(clippy::large_enum_variant)]
#[derive(Kind)]
pub enum InitEvent {
    Begin { context: InitContext },
    Inspected { config_exists: bool, account: bool },
    HealthChecked(Result<Health, CallError<CommonError>>),
    SecretEntered(String),
    AccountSignedIn(Result<(), String>),
    NameEntered(String),
    GenesisEntered(GenesisAnswer),
    Granted(Result<String, String>),
    TenantCreated(Result<Tenant, CallError<CreateTenantError>>),
    SignedIn(Result<(), String>),
    ConfigExported(Result<String, CallError<GetDeploymentConfigError>>),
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
    PromptSecret,
    PromptName,
    PromptGenesis {
        mattrax: bool,
        problem: Option<String>,
    },
    RequestServicesGrant {
        server_key: String,
        tenant_id: TenantId,
    },
    CreateTenant {
        server: String,
        tenant_id: TenantId,
        name: String,
        credential: CreationCredential,
        config: Option<Box<ResolvedConfig>>,
    },
    SignInToTenant {
        server: String,
        tenant_id: TenantId,
    },
    ExportConfig {
        server: String,
        tenant_id: TenantId,
        deployment: DeploymentId,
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
    TenantId::from_ulid(ulid::Ulid::from_parts(millis, u128::from_be_bytes(random)))
}

enum Choice {
    Creator(Creator),
    AskSecret,
}

fn choose_creator(context: &InitContext, health: &Health) -> Result<Choice, InitError> {
    let creation = &health.tenant_creation;
    if let Some(secret) = &context.secret {
        return if creation.secret {
            Ok(Choice::Creator(Creator::Secret(secret.clone())))
        } else {
            failed(format!(
                "{} doesn't accept a setup secret: its MATTRAX_TENANT_CREATORS lists no `secret:` entry. Unset {SETUP_SECRET_ENV} and leave out --secret to create the tenant with your Mattrax account",
                context.server
            ))
        };
    }
    match &health.services.key_id {
        Some(server_key) if creation.services => {
            return Ok(Choice::Creator(Creator::Services {
                server_key: server_key.clone(),
            }));
        }
        _ => {}
    }
    if !creation.secret {
        return failed(format!(
            "tenant creation is off on {}: its MATTRAX_TENANT_CREATORS is none",
            context.server
        ));
    }
    if context.interactive {
        Ok(Choice::AskSecret)
    } else {
        failed(format!(
            "{} creates tenants with its setup secret: pass --secret or set {SETUP_SECRET_ENV}",
            context.server
        ))
    }
}

fn planned(plan: Plan, account: bool, cx: &Cx<'_>) -> Next<Init> {
    if matches!(plan.creator, Creator::Services { .. }) && !account {
        return Next::new(
            Some(InitState::SigningInAccount { plan }),
            vec![InitEffect::SignInAccount],
        );
    }
    named_or_asked(&plan, cx)
}

fn named(plan: &Plan, name: String, cx: &Cx<'_>) -> Next<Init> {
    match &plan.creator {
        Creator::Secret(_) => asking_genesis(plan, name, None),
        Creator::Services { server_key } => {
            let tenant_id = generate_id(cx);
            Next::new(
                Some(InitState::Granting {
                    context: plan.context.clone(),
                    tenant_id: tenant_id.clone(),
                    name,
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
            "tenant creation is off on {server}. Its operator turns it on by setting MATTRAX_TENANT_CREATORS to a setup secret from `mttx setup-secret`, to `services` (every Mattrax account may create tenants), or to `mattrax:email=<address>` (one Mattrax account may)"
        ),
        CreateTenantError::InvalidGrant { detail } => {
            format!("{server} refused to create the tenant: {detail}")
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
                        account,
                    }),
                    vec![InitEffect::CheckHealth {
                        server: context.server.clone(),
                    }],
                ))
            }
            (
                Some(InitState::ReadingHealth { context, account }),
                InitEvent::HealthChecked(result),
            ) => {
                let health = result.map_err(|error| InitError::Failed(error.to_string()))?;
                if health.storage != HealthStatus::Ok || health.depot != HealthStatus::Ok {
                    return failed(format!(
                        "server '{}' is not healthy (storage: {:?}, database: {:?})",
                        context.server, health.storage, health.depot
                    ));
                }
                let mattrax = health.services.state != ServicesState::Off;
                match choose_creator(context, &health)? {
                    Choice::Creator(creator) => Ok(planned(
                        Plan {
                            context: context.clone(),
                            creator,
                            mattrax,
                        },
                        *account,
                        cx,
                    )),
                    Choice::AskSecret => Ok(Next::new(
                        Some(InitState::AskingSecret {
                            context: context.clone(),
                            mattrax,
                        }),
                        vec![InitEffect::PromptSecret],
                    )),
                }
            }
            (Some(InitState::AskingSecret { context, mattrax }), InitEvent::SecretEntered(raw)) => {
                match SetupSecret::new(&raw) {
                    Some(secret) => Ok(named_or_asked(
                        &Plan {
                            context: context.clone(),
                            creator: Creator::Secret(secret),
                            mattrax: *mattrax,
                        },
                        cx,
                    )),
                    None => Ok(Next::new(
                        Some(InitState::AskingSecret {
                            context: context.clone(),
                            mattrax: *mattrax,
                        }),
                        vec![InitEffect::PromptSecret],
                    )),
                }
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
                let Creator::Secret(secret) = &plan.creator else {
                    return Err(InitError::Invalid("only a setup secret sends a genesis"));
                };
                match parse_genesis(answer, plan.mattrax) {
                    Ok(genesis) => {
                        let tenant_id = generate_id(cx);
                        let config = genesis_config(&tenant_id, name, &genesis)
                            .map_err(|error| InitError::Failed(error.to_string()))?;
                        Ok(Next::new(
                            Some(InitState::Creating {
                                context: plan.context.clone(),
                                tenant_id: tenant_id.clone(),
                            }),
                            vec![InitEffect::CreateTenant {
                                server: plan.context.server.clone(),
                                tenant_id,
                                name: name.clone(),
                                credential: CreationCredential::Secret(secret.clone()),
                                config: Some(Box::new(config)),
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
                }),
                InitEvent::Granted(result),
            ) => {
                let grant = result.map_err(InitError::Failed)?;
                Ok(Next::new(
                    Some(InitState::Creating {
                        context: context.clone(),
                        tenant_id: tenant_id.clone(),
                    }),
                    vec![InitEffect::CreateTenant {
                        server: context.server.clone(),
                        tenant_id: tenant_id.clone(),
                        name: name.clone(),
                        credential: CreationCredential::Grant(grant),
                        config: None,
                    }],
                ))
            }
            (
                Some(InitState::Creating { context, tenant_id }),
                InitEvent::TenantCreated(result),
            ) => {
                let created = result.map_err(|error| create_error(&context.server, error))?;
                if created.id != *tenant_id {
                    return failed(format!(
                        "{} created tenant {} instead of the requested {}",
                        context.server, created.id, tenant_id
                    ));
                }
                let Some(deployment) = created.active_deployment else {
                    return failed(format!(
                        "{} created tenant {} without a deployment",
                        context.server, created.id
                    ));
                };
                Ok(Next::new(
                    Some(InitState::SigningIn {
                        context: context.clone(),
                        tenant_id: tenant_id.clone(),
                        deployment,
                    }),
                    vec![InitEffect::SignInToTenant {
                        server: context.server.clone(),
                        tenant_id: tenant_id.clone(),
                    }],
                ))
            }
            (
                Some(InitState::SigningIn {
                    context,
                    tenant_id,
                    deployment,
                }),
                InitEvent::SignedIn(result),
            ) => {
                result.map_err(|message| {
                    InitError::Failed(format!(
                        "created the tenant, but signing in to it failed: {message}"
                    ))
                })?;
                Ok(Next::new(
                    Some(InitState::Exporting {
                        context: context.clone(),
                        tenant_id: tenant_id.clone(),
                        deployment: deployment.clone(),
                    }),
                    vec![InitEffect::ExportConfig {
                        server: context.server.clone(),
                        tenant_id: tenant_id.clone(),
                        deployment: deployment.clone(),
                    }],
                ))
            }
            (
                Some(InitState::Exporting {
                    context, tenant_id, ..
                }),
                InitEvent::ConfigExported(result),
            ) => {
                let exported = result.map_err(|error| InitError::Failed(error.to_string()))?;
                let server = (!context.hosted).then_some(context.server.as_str());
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
        ReadingHealth : HealthChecked => AskingSecret,
        AskingSecret : SecretEntered => AskingSecret,
        AskingSecret : SecretEntered => AskingName,
        AskingSecret : SecretEntered => AskingGenesis,
        SigningInAccount : AccountSignedIn => AskingName,
        SigningInAccount : AccountSignedIn => Granting,
        AskingName : NameEntered => AskingName,
        AskingName : NameEntered => AskingGenesis,
        AskingName : NameEntered => Granting,
        AskingGenesis : GenesisEntered => AskingGenesis,
        AskingGenesis : GenesisEntered => Creating,
        Granting : Granted => Creating,
        Creating : TenantCreated => SigningIn,
        SigningIn : SignedIn => Exporting,
        Exporting : ConfigExported => Writing,
        Writing : Written => Done,
    }
}
