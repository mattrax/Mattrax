//! `mttx init`: create a tenant and write its configuration.
//!
//! The tenant is created with a creation grant: signed here by a creator key
//! the server trusts, or issued by Mattrax Cloud Services for the signed-in
//! Mattrax account. The tenant ID is chosen and recorded in `<config>.pending`
//! before the server is asked to create the tenant. An interrupted run
//! resumes from that file, and a retry can't create a second tenant. After
//! creating, `mttx init` signs in to the tenant, which proves its genesis
//! configuration lets someone in. The configuration and `AGENTS.md` are
//! written before the pending file is removed, so a finished init always
//! leaves a configuration behind.

use std::path::Path;
use std::str::FromStr as _;

use lexopt::prelude::*;
use mttx_api::CreateTenantResponse;
use mttx_client::creator::{CreatorKeys, sign_grant};
use mttx_client::init::{self, AdministratorBy, GenesisProvider};
use mttx_client::machines::{
    GenesisAnswer, GrantFailure, Init, InitContext, InitEffect, InitError, InitEvent, InitState,
};
use mttx_client::services::Services;
use mttx_client::{CLOUD_URL, Client, Context, Credentials, normalise_server};
use mttx_domain::{DeploymentVersion, Tenant, TenantId};
use mttx_machine::{Cx, run as run_machine};

use super::{Action, Command, print_action_help, tenant_client};
use crate::error::{Error, Usage};
use crate::prompt;
use crate::signin;

/// Guidance for coding agents working in a tenant's configuration repository.
const AGENTS_MD: &str = include_str!("../../templates/AGENTS.md");

pub const COMMAND: Command = Command {
    name: "init",
    about: "Create a tenant and write its configuration",
    actions: &[],
    run: Some(run),
};

pub const ACTION: Action = Action {
    name: "init",
    about: "Create a tenant and write its configuration at --config (default ./mattrax.yaml)",
    usage: "mttx init [--config <path>] [--server <url>] [--name <name>] [--abandon]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server = None;
    let mut name = None;
    let mut abandon = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") => server = Some(parser.value()?.string()?),
            Long("name") => name = Some(parser.value()?.string()?),
            Long("abandon") => abandon = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let config_path = crate::host::init_config_path()?;
    let pending_path = init::pending_path(&config_path);
    let context = crate::host::context()?;

    if abandon {
        let pending = init::read_pending(&context, &pending_path).map_err(crate::error::client)?;
        init::remove_pending(&context, &pending_path).map_err(crate::error::client)?;
        match pending {
            Some(pending) => println!(
                "Abandoned the tenant {} that was being created. If it was created, it stays on the server; delete it there if you don't need it.",
                pending.tenant_id
            ),
            None => println!("Nothing to abandon."),
        }
        return Ok(());
    }

    super::block_on(init(server, name, &config_path, &pending_path))
}

async fn init(
    server: Option<String>,
    name: Option<String>,
    config_path: &Path,
    pending_path: &Path,
) -> Result<(), Error> {
    let context = crate::host::context()?;
    let server = server
        .map(|server| normalise_server(&server))
        .unwrap_or_else(|| CLOUD_URL.to_owned());
    let mut state: Option<InitState> = None;
    let mut event = InitEvent::Begin {
        context: InitContext {
            config_path: config_path.to_path_buf(),
            pending_path: pending_path.to_path_buf(),
            server,
            name,
        },
    };
    let mut created_tenant: Option<Tenant> = None;
    let mut already_done = false;
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: &context,
        };
        let transition = match run_machine::<Init>(state.as_ref(), event, &cx) {
            Ok(transition) => transition,
            Err(InitError::ConfigExists) => {
                return Err(crate::error::msg(format!(
                    "a configuration already exists at '{}'; run `mttx validate` to check it",
                    config_path.display()
                )));
            }
            Err(other) => return Err(crate::error::msg(other.to_string())),
        };
        let (_, next) = transition.into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            match effect {
                InitEffect::CheckPath {
                    config_path,
                    pending_path,
                } => {
                    let pending = init::read_pending(&context, &pending_path)
                        .map_err(crate::error::client)?;
                    let config_exists = crate::host::is_file(&config_path)?;
                    let config_tenant = if config_exists && pending.is_some() {
                        super::resolve_config(&config_path)?
                            .config
                            .tenant
                            .id
                            .clone()
                    } else {
                        None
                    };
                    if !config_exists && let Some(pending) = &pending {
                        println!(
                            "Resuming the tenant {} from {}.",
                            pending.tenant_id,
                            pending_path.display()
                        );
                    }
                    next_event = Some(InitEvent::PathsChecked {
                        config_exists,
                        config_tenant,
                        pending,
                    });
                }
                InitEffect::CheckHealth { server } => {
                    let result = Client::new(&server, context.clone()).health().await;
                    next_event = Some(InitEvent::HealthChecked(result));
                }
                InitEffect::ListCreatorKeys => {
                    let result = CreatorKeys::load(&context)
                        .map(|file| file.keys.into_iter().map(|key| key.id).collect())
                        .map_err(|error| error.to_string());
                    next_event = Some(InitEvent::KeysListed(result));
                }
                InitEffect::CheckAccount => {
                    let credentials = Credentials::load(&context).map_err(crate::error::msg)?;
                    next_event = Some(InitEvent::AccountChecked(credentials.account.is_some()));
                }
                InitEffect::SignInAccount => {
                    println!("Sign in to your Mattrax account to create the tenant.");
                    let result = signin::sign_in_account()
                        .await
                        .map(drop)
                        .map_err(|error| error.to_string());
                    next_event = Some(InitEvent::AccountSignedIn(result));
                }
                InitEffect::PromptName => {
                    let name = prompt::ask("Tenant name: ")?;
                    next_event = Some(InitEvent::NameEntered(name));
                }
                InitEffect::PromptGenesis { mattrax, problem } => {
                    if let Some(problem) = problem {
                        eprintln!("{problem}");
                    }
                    next_event = Some(InitEvent::GenesisEntered(prompt_genesis(mattrax)?));
                }
                InitEffect::WritePending { path, pending } => {
                    let result = init::write_pending(&context, &path, &pending)
                        .map_err(|error| error.to_string());
                    next_event = Some(InitEvent::PendingWritten(result));
                }
                InitEffect::RemovePending { path } => {
                    init::remove_pending(&context, &path).map_err(crate::error::client)?;
                }
                InitEffect::SignKeyGrant {
                    key_id,
                    server,
                    tenant_id,
                } => {
                    let result = key_grant(&context, &key_id, &server, &tenant_id)
                        .map_err(GrantFailure::Failed);
                    next_event = Some(InitEvent::Granted(result));
                }
                InitEffect::RequestServicesGrant {
                    server_key,
                    tenant_id,
                } => {
                    let result = services_grant(&context, &server_key, &tenant_id).await;
                    next_event = Some(InitEvent::Granted(result));
                }
                InitEffect::CreateTenant {
                    server,
                    tenant_id,
                    name,
                    grant,
                    config,
                } => {
                    let result = Client::new(&server, context.clone())
                        .create_tenant_typed(
                            &tenant_id,
                            &name,
                            &grant,
                            config.map(|config| *config),
                        )
                        .await;
                    if let Ok(CreateTenantResponse { tenant }) = &result {
                        println!("Created tenant {} ({})", tenant.id, tenant.name);
                        created_tenant = Some(tenant.clone());
                    }
                    next_event = Some(InitEvent::TenantCreated(result));
                }
                InitEffect::SignInToTenant { server, tenant_id } => {
                    let result = sign_in_to_tenant(&server, &tenant_id)
                        .await
                        .map_err(|error| error.to_string());
                    next_event = Some(InitEvent::SignedIn(result));
                }
                InitEffect::ExportConfig { server, tenant_id } => {
                    let client = tenant_client(&server, &tenant_id).await?;
                    let result = client
                        .get_deployment_config_yaml_typed(&tenant_id, first_version()?)
                        .await;
                    next_event = Some(InitEvent::ConfigExported(result));
                }
                InitEffect::WriteConfig {
                    config_path,
                    contents,
                } => {
                    crate::host::write_file(&config_path, contents.as_bytes())?;
                    if let Err(error) = super::resolve_config(&config_path) {
                        let _ = context.files.remove(&config_path);
                        next_event = Some(InitEvent::Written(Err(error.to_string())));
                    } else {
                        write_agents_md(&config_path)?;
                        next_event = Some(InitEvent::Written(Ok(())));
                    }
                }
                InitEffect::ReportAlreadyDone {
                    config_path,
                    tenant_id,
                } => {
                    already_done = true;
                    println!(
                        "{} already has tenant {}; nothing to do.",
                        config_path.display(),
                        tenant_id
                    );
                }
            }
        }
        if let Some(next_event) = next_event {
            event = next_event;
        } else if matches!(state, Some(InitState::Done)) {
            break;
        } else {
            return Err(crate::error::msg("init ended unexpectedly".to_owned()));
        }
    }
    if already_done {
        return Ok(());
    }
    if created_tenant.is_none() {
        println!("The tenant was created.");
    }
    println!("Wrote {}", config_path.display());
    println!();
    println!("Next steps:");
    println!("  1. Run `mttx validate` to check the configuration");
    println!("  2. Run `mttx deployment create -m 'Initial deployment'`");
    Ok(())
}

/// Asks for the genesis configuration's sign-in provider and first administrator.
fn prompt_genesis(mattrax: bool) -> Result<GenesisAnswer, Error> {
    println!("The tenant needs a sign-in provider and its first administrator.");
    let use_mattrax = if mattrax {
        let answer = prompt::ask(
            "Sign in through Mattrax SSO or your own OpenID Connect provider? [mattrax/oidc] (mattrax): ",
        )?;
        !answer.eq_ignore_ascii_case("oidc")
    } else {
        println!("Cloud Services is off on this server, so use your own OpenID Connect provider.");
        false
    };
    let provider = if use_mattrax {
        GenesisProvider::Mattrax
    } else {
        println!(
            "The provider must be a public client with no client secret, because the first configuration can't hold secrets. Add a secret in a later deployment if your provider needs one."
        );
        GenesisProvider::Oidc {
            issuer: prompt::ask("Issuer URL: ")?,
            client_id: prompt::ask("Client ID: ")?,
        }
    };
    let by = if use_mattrax {
        let answer = prompt::ask(
            "Narrow the first administrator by email or subject? [email/subject] (email): ",
        )?;
        if answer.eq_ignore_ascii_case("subject") {
            AdministratorBy::Subject
        } else {
            AdministratorBy::Email
        }
    } else {
        println!(
            "The subject (sub) is recommended. Email only matches when your provider sends email_verified: true."
        );
        let answer = prompt::ask(
            "Narrow the first administrator by subject or email? [subject/email] (subject): ",
        )?;
        if answer.eq_ignore_ascii_case("email") {
            AdministratorBy::Email
        } else {
            AdministratorBy::Subject
        }
    };
    let administrator = match by {
        AdministratorBy::Email => prompt::ask("First administrator's email: ")?,
        AdministratorBy::Subject => prompt::ask("First administrator's subject: ")?,
    };
    Ok(GenesisAnswer {
        provider,
        by,
        administrator,
    })
}

fn key_grant(
    context: &Context,
    key_id: &str,
    server: &str,
    tenant: &TenantId,
) -> Result<String, String> {
    let file = CreatorKeys::load(context).map_err(|error| error.to_string())?;
    let stored = file
        .keys
        .iter()
        .find(|key| key.id == key_id)
        .ok_or_else(|| format!("the creator key {key_id} is not on this machine"))?;
    let key = stored.key.load()?;
    sign_grant(
        &key,
        server,
        tenant,
        context.clock.now().unix_millis() / 1000,
    )
}

async fn services_grant(
    context: &Context,
    server_key: &str,
    tenant: &TenantId,
) -> Result<String, GrantFailure> {
    let credentials = Credentials::load(context).map_err(GrantFailure::Failed)?;
    let account = credentials
        .account
        .ok_or_else(|| GrantFailure::Failed(mttx_client::Error::AccountSignedOut.to_string()))?;
    Services::new(&account.services_url, context.clone())
        .tenant_grant(&account.token, server_key, tenant)
        .await
        .map_err(|error| match error {
            mttx_client::Error::NotAllowed(message) => GrantFailure::NotAllowed(message),
            other => GrantFailure::Failed(other.to_string()),
        })
}

/// Signs in to the new tenant, with a credential already held when one works,
/// and checks the sign-in has permissions there.
async fn sign_in_to_tenant(server: &str, tenant: &TenantId) -> Result<(), Error> {
    let client = match tenant_client(server, tenant).await {
        Ok(client) => client,
        Err(error)
            if matches!(
                error.downcast_ref::<mttx_client::Error>(),
                Some(mttx_client::Error::TenantSignInNeeded { .. })
            ) =>
        {
            println!("Sign in to the new tenant to check that its configuration lets you in.");
            signin::sign_in_and_store(server, Some(tenant)).await?;
            tenant_client(server, tenant).await?
        }
        Err(error) => return Err(error),
    };
    let view = client
        .get_tenant(tenant)
        .await
        .map_err(crate::error::client)?;
    if view.permissions.is_empty() {
        return Err(crate::error::msg(format!(
            "signed in as {}, who has no permissions in the tenant",
            view.actor
                .email
                .as_ref()
                .map_or(view.actor.subject.clone(), ToString::to_string)
        )));
    }
    println!("Signed in to the tenant: {}", view.permissions.join(", "));
    Ok(())
}

fn write_agents_md(config_path: &Path) -> Result<(), Error> {
    let directory = config_path.parent().unwrap_or_else(|| Path::new("."));
    let agents_path = directory.join("AGENTS.md");
    if crate::host::is_file(&agents_path)? {
        println!(
            "Skipped {} because it already exists",
            agents_path.display()
        );
    } else {
        crate::host::write_file(&agents_path, AGENTS_MD.as_bytes())?;
        println!("Wrote {}", agents_path.display());
    }
    Ok(())
}

fn first_version() -> Result<DeploymentVersion, Error> {
    DeploymentVersion::from_str("1").map_err(|error| crate::error::msg(error.to_string()))
}
