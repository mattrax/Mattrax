//! `mttx init`: create a tenant and write its configuration.
//!
//! The tenant ID is chosen and recorded in `<config>.pending` before the server
//! is asked to create the tenant. An interrupted run resumes from that file, and
//! a retry can't create a second tenant. The configuration and `AGENTS.md` are
//! written before the pending file is removed, so a finished init always leaves
//! a configuration behind.

use std::path::Path;
use std::str::FromStr as _;

use lexopt::prelude::*;
use mttx_api::CreateTenantResponse;
use mttx_client::init;
use mttx_client::machines::{
    GoneReason, Init, InitContext, InitEffect, InitError, InitEvent, InitState, SignInEffect,
    SignInEvent,
};
use mttx_client::{CLOUD_URL, Client, Context, normalise_server};
use mttx_domain::{DeploymentVersion, Tenant};
use mttx_machine::{Cx, run as run_machine};

use super::{Action, Command, print_action_help};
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
                "Abandoned the tenant {} that was being created. It stays on the server; delete it there if you don't need it.",
                pending.tenant_id
            ),
            None => println!("Nothing to abandon."),
        }
        return Ok(());
    }

    super::block_on(init(server, name, &config_path, &pending_path))
}

fn map_error(error: InitError) -> Error {
    crate::error::msg(error.to_string())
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
    let init_context = InitContext {
        config_path: config_path.to_path_buf(),
        pending_path: pending_path.to_path_buf(),
        server,
        name,
    };
    let mut state: Option<InitState> = None;
    let mut event = InitEvent::Begin {
        context: init_context.clone(),
    };
    let mut created_tenant: Option<Tenant> = None;
    let mut already_done = false;
    let mut relogged_in = false;
    loop {
        let cx = Cx {
            now: context.clock.now().to_offset_date_time(),
            entropy: &context,
        };
        let transition = match run_machine::<Init>(state.as_ref(), event, &cx) {
            Ok(transition) => transition,
            Err(InitError::SessionExpired) if !relogged_in => {
                relogged_in = true;
                signin::sign_in_and_store(&init_context.server, None).await?;
                state = None;
                event = InitEvent::Begin {
                    context: init_context.clone(),
                };
                continue;
            }
            Err(InitError::ConfigExists) => {
                return Err(crate::error::msg(format!(
                    "a configuration already exists at '{}'; run `mttx validate` to check it",
                    config_path.display()
                )));
            }
            Err(other) => return Err(map_error(other)),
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
                        match super::resolve_config(&config_path) {
                            Ok(resolved) => resolved.config.tenant.id.clone(),
                            Err(error) => return Err(error),
                        }
                    } else {
                        None
                    };
                    if !config_exists
                        && let Some(pending) = &pending
                    {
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
                    let probe = Client::new(&server, context.clone())
                        .map_err(crate::error::client)?;
                    let result = probe.health().await;
                    next_event = Some(InitEvent::HealthChecked(result));
                }
                InitEffect::CheckSession { server } => {
                    let client = Client::new(&server, context.clone())
                        .map_err(crate::error::client)?;
                    let result = if client.stored().is_some() {
                        match client.session_typed().await {
                            Ok(session) => Ok(Some(session)),
                            Err(error) => Err(error),
                        }
                    } else {
                        Ok(None)
                    };
                    next_event = Some(InitEvent::SessionChecked(result));
                }
                InitEffect::SignIn(effect) => {
                    if let Some(event) =
                        run_signin_effect(&context, &init_context.server, effect).await?
                    {
                        next_event = Some(InitEvent::SignIn(event));
                    }
                }
                InitEffect::PromptName => {
                    let name = prompt::ask("Tenant name: ")?;
                    next_event = Some(InitEvent::NameEntered(name));
                }
                InitEffect::WritePending { path, pending } => {
                    let result = init::write_pending(&context, &path, &pending);
                    if matches!(state, Some(InitState::Reserving { .. })) {
                        next_event = Some(InitEvent::PendingWritten(
                            result.map_err(|error| error.to_string()),
                        ));
                    } else {
                        result.map_err(crate::error::client)?;
                    }
                }
                InitEffect::RemovePending { path } => {
                    init::remove_pending(&context, &path).map_err(crate::error::client)?;
                }
                InitEffect::CreateTenant {
                    server,
                    tenant_id,
                    name,
                } => {
                    let client = Client::new(&server, context.clone())
                        .map_err(crate::error::client)?;
                    let result = client.create_tenant_typed(&tenant_id, &name).await;
                    if let Ok(CreateTenantResponse::Created { tenant }) = &result {
                        created_tenant = Some(tenant.clone());
                    }
                    next_event = Some(InitEvent::TenantCreated(result));
                }
                InitEffect::OpenBrowser { approve_url } => {
                    println!("Open this URL to approve the tenant:");
                    println!("  {approve_url}");
                    signin::open_browser(&approve_url);
                    println!("Waiting for approval...");
                }
                InitEffect::PollTenant { server, tenant_id } => {
                    let client = Client::new(&server, context.clone())
                        .map_err(crate::error::client)?;
                    let result = client.get_tenant_typed(&tenant_id).await;
                    if let Ok(view) = &result {
                        created_tenant = Some(view.tenant.clone());
                    }
                    next_event = Some(InitEvent::Polled(result));
                }
                InitEffect::ExportConfig { server, tenant_id } => {
                    let client = Client::new(&server, context.clone())
                        .map_err(crate::error::client)?;
                    let version = first_version()?;
                    let result = client.get_deployment_config_yaml_typed(&tenant_id, version).await;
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
                        let directory = config_path.parent().unwrap_or_else(|| Path::new("."));
                        let agents_path = directory.join("AGENTS.md");
                        if crate::host::is_file(&agents_path)? {
                            println!("Skipped {} because it already exists", agents_path.display());
                        } else {
                            crate::host::write_file(&agents_path, AGENTS_MD.as_bytes())?;
                            println!("Wrote {}", agents_path.display());
                        }
                        next_event = Some(InitEvent::Written(Ok(())));
                    }
                }
                InitEffect::Sleep(duration) => {
                    let duration = std::time::Duration::try_from(duration)
                        .map_err(|error| crate::error::msg(format!("invalid sleep: {error}")))?;
                    tokio::time::sleep(duration).await;
                    next_event = Some(InitEvent::Due);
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
                InitEffect::ReportWrongIdentity {
                    expected_provider,
                    expected_subject,
                } => {
                    println!(
                        "This tenant was started by another account ({expected_provider}/{expected_subject}). Sign in as that account to continue."
                    );
                    next_event = Some(InitEvent::Continue);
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
    if let Some(tenant) = created_tenant {
        println!("Created tenant {} ({})", tenant.id, tenant.name);
    }
    println!("Wrote {}", config_path.display());
    println!();
    println!("Next steps:");
    println!("  1. Run `mttx validate` to check the configuration");
    println!("  2. Run `mttx deployment create -m 'Initial deployment'`");
    Ok(())
}

async fn run_signin_effect(
    context: &Context,
    server: &str,
    effect: SignInEffect,
) -> Result<Option<SignInEvent>, Error> {
    match effect {
        SignInEffect::RequestAuthorization { tenant } => {
            let client = Client::with_credential(server, context.clone(), None);
            let result = client.device_authorization(tenant.as_ref()).await;
            Ok(Some(SignInEvent::Authorized(result)))
        }
        SignInEffect::OpenBrowser {
            user_code,
            approve_url,
        } => {
            println!("Open this URL in your browser and approve the sign-in:");
            println!("  {approve_url}");
            println!("Enter this code on that page: {user_code}");
            signin::open_browser(&approve_url);
            Ok(None)
        }
        SignInEffect::PollToken { device_code, key } => {
            let client = Client::with_credential(server, context.clone(), None);
            let result = client.device_token_typed(&key, &device_code).await;
            Ok(Some(SignInEvent::Polled(result)))
        }
        SignInEffect::Sleep(duration) => {
            let duration = std::time::Duration::try_from(duration)
                .map_err(|error| crate::error::msg(format!("invalid sleep: {error}")))?;
            tokio::time::sleep(duration).await;
            Ok(Some(SignInEvent::Due))
        }
        SignInEffect::CheckSession { token, key } => {
            let client = Client::with_credential(server, context.clone(), None);
            let result = client.session_with_key_typed(&token, &key).await;
            Ok(Some(SignInEvent::Session(result)))
        }
        SignInEffect::SaveCredential(credential) => {
            let result = mttx_client::store_sign_in(context, server, credential.clone()).await;
            match result {
                Ok(stored) => {
                    if let Some(error) = &stored.previous_sign_out_error {
                        eprintln!(
                            "warning: could not end the earlier session on the server: {error}"
                        );
                    }
                    println!("Signed in to {} as {}", stored.server, credential.account());
                    Ok(Some(SignInEvent::Saved(Ok(()))))
                }
                Err(error) => Ok(Some(SignInEvent::Saved(Err(error.to_string())))),
            }
        }
        SignInEffect::Abort(reason) => Err(crate::error::msg(match reason {
            GoneReason::Denied => "the sign-in was denied on the approval page".to_owned(),
            GoneReason::Expired | GoneReason::TimedOut => {
                "the sign-in request expired before it was approved; run `mttx auth login` again"
                    .to_owned()
            }
        })),
    }
}

fn first_version() -> Result<DeploymentVersion, Error> {
    DeploymentVersion::from_str("1").map_err(|error| crate::error::msg(error.to_string()))
}
