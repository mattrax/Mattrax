//! `mttx init`: create a tenant and write its configuration.
//!
//! The tenant is created with a creation grant: signed here by a creator key,
//! or issued by Mattrax Cloud Services for the signed-in Mattrax account.
//! After creating, `mttx init` signs in to the tenant, which proves its
//! genesis configuration lets someone in.

use std::path::Path;
use std::str::FromStr as _;

use lexopt::prelude::*;
use mttx_api::CreateTenantResponse;
use mttx_client::creator::sign_grant;
use mttx_client::init::{AdministratorBy, GenesisProvider};
use mttx_client::machines::{
    GenesisAnswer, Init, InitContext, InitEffect, InitEvent, InitState, LocalKey,
};
use mttx_client::services::Services;
use mttx_client::{CLOUD_URL, Client, Context, Credentials, normalise_server};
use mttx_domain::{DeploymentVersion, TenantId};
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
    usage: "mttx init [--config <path>] [--server <url>] [--name <name>] [--key <name>]",
    run: run_action,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    run_action(parser, &ACTION)
}

fn run_action(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut server = None;
    let mut name = None;
    let mut key = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("server") => server = Some(parser.value()?.string()?),
            Long("name") => name = Some(parser.value()?.string()?),
            Long("key") => key = Some(parser.value()?.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let config_path = crate::host::init_config_path()?;
    super::block_on(init(InitContext {
        server: server
            .map(|server| normalise_server(&server))
            .unwrap_or_else(|| CLOUD_URL.to_owned()),
        config_path,
        name,
        key,
    }))
}

async fn init(init_context: InitContext) -> Result<(), Error> {
    let context = crate::host::context()?;
    let config_path = init_context.config_path.clone();
    let mut state: Option<InitState> = None;
    let mut event = InitEvent::Begin {
        context: init_context,
    };
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: &context,
        };
        let (_, next) = run_machine::<Init>(state.as_ref(), event, &cx)
            .map_err(|error| crate::error::msg(error.to_string()))?
            .into_parts();
        state = next.state;
        let mut next_event = None;
        for effect in next.effects {
            next_event = Some(match effect {
                InitEffect::Inspect { config_path } => {
                    let credentials = Credentials::load(&context).map_err(crate::error::msg)?;
                    InitEvent::Inspected {
                        config_exists: crate::host::is_file(&config_path)?,
                        keys: credentials
                            .creator_keys
                            .into_iter()
                            .map(|key| LocalKey {
                                name: key.name,
                                id: key.id,
                            })
                            .collect(),
                        account: credentials.account.is_some(),
                    }
                }
                InitEffect::CheckHealth { server } => {
                    InitEvent::HealthChecked(Client::new(&server, context.clone()).health().await)
                }
                InitEffect::SignInAccount => {
                    println!("Sign in to your Mattrax account to create the tenant.");
                    InitEvent::AccountSignedIn(
                        signin::sign_in_account()
                            .await
                            .map(drop)
                            .map_err(|error| error.to_string()),
                    )
                }
                InitEffect::PromptName => InitEvent::NameEntered(prompt::ask("Tenant name: ")?),
                InitEffect::PromptGenesis { mattrax, problem } => {
                    if let Some(problem) = problem {
                        eprintln!("{problem}");
                    }
                    InitEvent::GenesisEntered(prompt_genesis(mattrax)?)
                }
                InitEffect::SignKeyGrant {
                    key_id,
                    server,
                    tenant_id,
                } => InitEvent::Granted(key_grant(&context, &key_id, &server, &tenant_id)),
                InitEffect::RequestServicesGrant {
                    server_key,
                    tenant_id,
                } => InitEvent::Granted(services_grant(&context, &server_key, &tenant_id).await),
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
                    }
                    InitEvent::TenantCreated(result)
                }
                InitEffect::SignInToTenant { server, tenant_id } => InitEvent::SignedIn(
                    sign_in_to_tenant(&server, &tenant_id)
                        .await
                        .map_err(|error| error.to_string()),
                ),
                InitEffect::ExportConfig { server, tenant_id } => {
                    let client = tenant_client(&server, &tenant_id).await?;
                    InitEvent::ConfigExported(
                        client
                            .get_deployment_config_yaml_typed(&tenant_id, first_version()?)
                            .await,
                    )
                }
                InitEffect::WriteConfig {
                    config_path,
                    contents,
                } => {
                    crate::host::write_file(&config_path, contents.as_bytes())?;
                    if let Err(error) = super::resolve_config(&config_path) {
                        let _ = context.files.remove(&config_path);
                        InitEvent::Written(Err(error.to_string()))
                    } else {
                        write_agents_md(&config_path)?;
                        InitEvent::Written(Ok(()))
                    }
                }
            });
        }
        match next_event {
            Some(next) => event = next,
            None if matches!(state, Some(InitState::Done)) => break,
            None => return Err(crate::error::msg("init ended unexpectedly".to_owned())),
        }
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
    let mut choices = [
        ("email", AdministratorBy::Email),
        ("subject", AdministratorBy::Subject),
    ];
    if !use_mattrax {
        println!(
            "The subject (sub) is recommended. Email only matches when your provider sends email_verified: true."
        );
        choices.reverse();
    }
    let [(default, _), (other, by_other)] = choices;
    let answer = prompt::ask(&format!(
        "Narrow the first administrator by {default} or {other}? [{default}/{other}] ({default}): "
    ))?;
    let (label, by) = if answer.eq_ignore_ascii_case(other) {
        (other, by_other)
    } else {
        choices[0]
    };
    let administrator = prompt::ask(&format!("First administrator's {label}: "))?;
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
    let credentials = Credentials::load(context)?;
    let stored = credentials
        .creator_keys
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
) -> Result<String, String> {
    let account = Credentials::load(context)?
        .account
        .ok_or_else(|| mttx_client::Error::AccountSignedOut.to_string())?;
    Services::new(&account.services_url, context.clone())
        .tenant_grant(&account.token, server_key, tenant)
        .await
        .map_err(|error| error.to_string())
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
