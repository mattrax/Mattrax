//! `mttx deployment ...`: create, inspect, approve and export deployments.

use std::env;
use std::path::PathBuf;
use std::str::FromStr;

use lexopt::prelude::*;
use mttx_domain::{DeploymentDetail, DeploymentStatus, DeploymentVersion, TenantId};

use super::{Action, Command, print_action_help};
use crate::error::{Error, Reported, Usage};
use crate::prompt;
use mttx_client::config as config_file;
use mttx_client::deployment;
use mttx_client::{CLOUD_URL, Client};

pub const COMMAND: Command = Command {
    name: "deployment",
    about: "Stage, inspect, approve and export deployments",
    actions: &[CREATE, LIST, LS, GET, APPROVE, PROMOTE, EXPORT],
    run: None,
};

const CREATE: Action = Action {
    name: "create",
    about: "Resolve, validate and stage a new deployment",
    usage: "mttx deployment create [-m <message>] [--jobs <n>]",
    run: create,
};
const LIST: Action = Action {
    name: "list",
    about: "List deployments",
    usage: "mttx deployment list",
    run: list,
};
const LS: Action = Action {
    name: "ls",
    about: "List deployments",
    usage: "mttx deployment ls",
    run: list,
};
const GET: Action = Action {
    name: "get",
    about: "Show one deployment",
    usage: "mttx deployment get <version>",
    run: get,
};
const APPROVE: Action = Action {
    name: "approve",
    about: "Approve a pending deployment and make it active",
    usage: "mttx deployment approve [version] [--force] [--yes]",
    run: approve,
};
const PROMOTE: Action = Action {
    name: "promote",
    about: "Promote an approved deployment to active",
    usage: "mttx deployment promote <version>",
    run: promote,
};
const EXPORT: Action = Action {
    name: "export",
    about: "Download a deployment's configuration to a directory",
    usage: "mttx deployment export [--tenant <id>] <version> <dir>",
    run: export,
};

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}

fn default_jobs(value: Option<usize>) -> usize {
    value
        .or_else(|| {
            env::var("MTTX_UPLOAD_JOBS")
                .ok()
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(8)
        .clamp(1, 64)
}

fn print_warnings(warnings: &[mttx_domain::Issue]) {
    for warning in warnings {
        eprintln!("warning: [{}] {}", warning.code, warning.message);
    }
}

fn create(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut message = None;
    let mut jobs = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Short('m') | Long("message") => message = Some(parser.value()?.string()?),
            Long("jobs") => {
                jobs = Some(
                    parser
                        .value()?
                        .parse::<usize>()
                        .map_err(|error| Usage::new(format!("invalid --jobs value: {error}")))?,
                );
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let jobs = default_jobs(jobs);

    let path = config_file::load_path().map_err(crate::error::msg)?;
    let resolved =
        mttx_config::resolve(&path).map_err(|diagnostics| Reported(diagnostics.render()))?;
    if !resolved.warnings.is_empty() {
        let warnings = mttx_config::Diagnostics::from_parts(
            resolved.warnings.clone(),
            resolved.sources.clone(),
        );
        eprintln!("{}", warnings.render());
    }
    let tenant = resolved.config.tenant.id.clone().ok_or_else(|| {
        format!(
            "{} does not set `tenant.id`; run `mttx init` or add it",
            path.display()
        )
    })?;
    let server = resolved
        .config
        .tenant
        .server
        .clone()
        .unwrap_or_else(|| CLOUD_URL.to_owned());

    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        if resolved
            .config
            .tenant
            .apple
            .as_ref()
            .and_then(|apple| apple.apns.as_ref())
            .is_some()
            && let Ok(status) = client.get_apple_apns(&tenant).await
        {
            for warning in status.warnings {
                eprintln!("warning: {warning}");
            }
        }
        let deployment = deployment::create(&mut client, &tenant, &resolved, message, jobs)
            .await
            .map_err(crate::error::client)?;
        println!(
            "Created deployment v{} (pending approval)",
            deployment.version
        );
        if !deployment.warnings.is_empty() {
            print_warnings(&deployment.warnings);
            println!(
                "This deployment has warnings. Approve it with `mttx deployment approve {} --force` to acknowledge them.",
                deployment.version
            );
        }
        Ok::<(), Error>(())
    })
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let page = deployment::list(&mut client, &tenant).await?;
        let active = page.active;
        let rows = page.items;
        if rows.is_empty() {
            println!("No deployments.");
            return Ok(());
        }
        println!(
            "{:<8} {:<10} {:<8} {:<20} {:<24} MESSAGE",
            "VERSION", "STATUS", "ACTIVE", "CREATED", "BY"
        );
        for at in rows {
            let status = match at.status {
                DeploymentStatus::Pending if at.base != active => "stale".to_owned(),
                DeploymentStatus::Pending => "pending".to_owned(),
                DeploymentStatus::Approved => "approved".to_owned(),
            };
            println!(
                "{:<8} {:<10} {:<8} {:<20} {:<24} {}",
                at.version,
                status,
                if at.active { "*" } else { "" },
                at.created_at.to_string(),
                at.created_by.to_string(),
                at.message.unwrap_or_default()
            );
        }
        Ok::<(), Error>(())
    })
}

fn get(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut version_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => version_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let version_text = version_arg.ok_or_else(|| Usage::new("a deployment version is required"))?;
    let version = DeploymentVersion::from_str(&version_text).map_err(|error| error.to_string())?;
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let detail = client.get_deployment(&tenant, version).await?;
        print_detail(&detail);
        Ok::<(), Error>(())
    })
}

fn print_detail(detail: &DeploymentDetail) {
    let deployment = &detail.deployment;
    println!("Version:    {}", deployment.version);
    println!(
        "Status:     {}",
        match deployment.status {
            DeploymentStatus::Pending => "pending",
            DeploymentStatus::Approved => "approved",
        }
    );
    println!(
        "Active:     {}",
        if deployment.active { "yes" } else { "no" }
    );
    println!(
        "Base:       {}",
        deployment
            .base
            .map(|version| version.to_string())
            .unwrap_or_else(|| "none".to_owned())
    );
    println!(
        "Created:    {} by {}",
        deployment.created_at, deployment.created_by
    );
    if let Some(approved_at) = deployment.approved_at {
        println!(
            "Approved:   {} by {}",
            approved_at,
            deployment
                .approved_by
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "unknown".to_owned())
        );
    }
    if let Some(message) = &deployment.message {
        println!("Message:    {message}");
    }
    if !deployment.warnings.is_empty() {
        println!("Warnings ({}):", deployment.warnings.len());
        for warning in &deployment.warnings {
            println!("  [{}] {}", warning.code, warning.message);
        }
    }
    println!("Secrets ({}):", detail.secrets.len());
    for secret in &detail.secrets {
        println!("  {secret}");
    }
    println!("Files ({}):", detail.files.len());
    for file in &detail.files {
        println!("  {}  {} bytes", file.sha256, file.size);
    }
}

fn approve(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut version_arg = None;
    let mut force = false;
    let mut yes = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("force") => force = true,
            Short('y') | Long("yes") => yes = true,
            Value(value) => version_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    let version = match version_arg {
        Some(text) => Some(DeploymentVersion::from_str(&text).map_err(|e| e.to_string())?),
        None => None,
    };
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let version = match version {
            Some(version) => version,
            None => deployment::latest_pending(&mut client, &tenant)
                .await?
                .ok_or_else(|| crate::error::msg("no pending deployment to approve".to_owned()))?,
        };
        if !yes {
            let question = if force {
                format!("Approve deployment v{version} with --force?")
            } else {
                format!("Approve deployment v{version} and make it active?")
            };
            if !prompt::confirm(&question, true)? {
                println!("Cancelled.");
                return Ok(());
            }
        }
        let deployment = match client.approve_deployment(&tenant, version, force).await {
            Ok(deployment) => deployment,
            Err(mttx_client::Error::Api(api)) if api.problem.code == "unacknowledged-warnings" => {
                if let Some(warnings) = &api.problem.issues {
                    print_warnings(warnings);
                }
                return Err(crate::error::msg(format!(
                    "deployment v{version} has warnings; approve with `--force` to acknowledge them"
                )));
            }
            Err(error) => return Err(crate::error::client(error)),
        };
        println!("Approved deployment v{}", deployment.version);
        if !deployment.warnings.is_empty() {
            print_warnings(&deployment.warnings);
        }
        Ok::<(), Error>(())
    })
}

fn promote(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut version_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Value(value) => version_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let version_text = version_arg.ok_or_else(|| Usage::new("a deployment version is required"))?;
    let version = DeploymentVersion::from_str(&version_text).map_err(|error| error.to_string())?;
    let metadata = config_file::load_metadata()?;
    let tenant = metadata.tenant_id()?;
    let server = metadata.server_url();
    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let deployment = client.promote_deployment(&tenant, version).await?;
        println!("Promoted deployment v{}", deployment.version);
        Ok::<(), Error>(())
    })
}

fn export(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let mut tenant_arg: Option<TenantId> = None;
    let mut jobs = None;
    let mut positionals: Vec<String> = Vec::new();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(());
            }
            Long("tenant") => {
                let value = parser.value()?.string()?;
                tenant_arg = Some(TenantId::parse(&value).map_err(|error| error.to_string())?);
            }
            Long("jobs") => {
                jobs = Some(
                    parser
                        .value()?
                        .parse::<usize>()
                        .map_err(|error| Usage::new(format!("invalid --jobs value: {error}")))?,
                );
            }
            Value(value) => positionals.push(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    if positionals.len() != 2 {
        return Err(
            Usage::new("usage: mttx deployment export [--tenant <id>] <version> <dir>").into(),
        );
    }
    let version =
        DeploymentVersion::from_str(&positionals[0]).map_err(|error| error.to_string())?;
    let directory = PathBuf::from(&positionals[1]);
    let _ = default_jobs(jobs);

    let metadata = config_file::load_metadata().ok();
    let tenant = match tenant_arg {
        Some(tenant) => tenant,
        None => metadata
            .as_ref()
            .ok_or_else(|| {
                crate::error::msg("no configuration found; pass --tenant <id>".to_owned())
            })?
            .tenant_id()?,
    };
    let server = metadata
        .as_ref()
        .map(|metadata| metadata.server_url())
        .unwrap_or_else(|| CLOUD_URL.to_owned());

    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        deployment::export(&mut client, &tenant, version, &directory).await?;
        println!("Exported deployment v{version} to {}", directory.display());
        Ok::<(), Error>(())
    })
}
