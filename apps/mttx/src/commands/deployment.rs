//! `mttx deployment ...`: create, inspect, approve and export deployments.

use mttx_api::{ApproveDeploymentRequest, DeploymentPath, TenantPath};
use std::path::PathBuf;
use std::str::FromStr;

use lexopt::prelude::*;
use mttx_domain::{DeploymentDetail, DeploymentState, DeploymentVersion};

use super::{
    Kind, Node, block_on, print_config_warnings, print_help, selected_config, server_url,
    with_tenant,
};
use crate::error::{Error, Usage};
use crate::prompt;
use mttx_api::EndpointError;
use mttx_client::CallError;
use mttx_client::deployment;

pub const COMMAND: Node = Node {
    name: "deployment",
    about: "Stage, inspect, approve and export deployments",
    usage: "mttx deployment <action>",
    kind: Kind::Group {
        children: &[CREATE, LIST, LS, GET, APPROVE, EXPORT],
        default: None,
    },
};

const CREATE: Node = Node {
    name: "create",
    about: "Resolve, validate and stage a new deployment",
    usage: "mttx deployment create [-m <message>] [--jobs <n>]",
    kind: Kind::Leaf(create),
};
const LIST: Node = Node {
    name: "list",
    about: "List deployments",
    usage: "mttx deployment list",
    kind: Kind::Leaf(list),
};
const LS: Node = Node {
    name: "ls",
    about: "List deployments",
    usage: "mttx deployment ls",
    kind: Kind::Leaf(list),
};
const GET: Node = Node {
    name: "get",
    about: "Show one deployment",
    usage: "mttx deployment get <version>",
    kind: Kind::Leaf(get),
};
const APPROVE: Node = Node {
    name: "approve",
    about: "Approve a pending deployment and make it active",
    usage: "mttx deployment approve [version] [--force] [--yes]",
    kind: Kind::Leaf(approve),
};
const EXPORT: Node = Node {
    name: "export",
    about: "Download a deployment's configuration to a directory",
    usage: "mttx deployment export <version> <dir> [--jobs <n>]",
    kind: Kind::Leaf(export),
};

fn default_jobs(value: Option<usize>) -> Result<usize, Error> {
    let jobs = match value {
        Some(jobs) => jobs,
        None => crate::host::upload_jobs()?.unwrap_or(8),
    };
    Ok(jobs.clamp(1, 64))
}

fn print_warnings(warnings: &[mttx_domain::Issue]) {
    for warning in warnings {
        eprintln!("warning: [{}] {}", warning.code, warning.message);
    }
}

fn create(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut message = None;
    let mut jobs = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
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
    let jobs = default_jobs(jobs)?;

    let (_, resolved) = selected_config()?;
    print_config_warnings(&resolved);
    let tenant = resolved.config.tenant.id.clone().ok_or_else(|| {
        crate::error::msg(
            "the configuration does not set `tenant.id`; run `mttx init` or add it".to_owned(),
        )
    })?;
    let server = server_url(&resolved);

    block_on(super::signed_in(&server, &tenant, true, async |client| {
        if super::apple::uses_apple(&resolved.config)
            && let Ok(status) = client
                .get_apple_apns(TenantPath {
                    tenant: tenant.clone(),
                })
                .await
        {
            print_warnings(&status.warnings);
        }
        let deployment = deployment::create(client, &tenant, &resolved, message.clone(), jobs)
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
    }))
}

fn list(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    if !super::no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let active = deployment::active_deployment(client, tenant).await?;
        let page = deployment::list(client, tenant).await?;
        let rows = page.items;
        if rows.is_empty() {
            println!("No deployments.");
            return Ok(());
        }
        println!(
            "{:<8} {:<10} {:<20} {:<24} MESSAGE",
            "VERSION", "STATE", "CREATED", "BY"
        );
        for at in rows {
            let state = match at.state {
                DeploymentState::Pending if at.base != active => "stale".to_owned(),
                DeploymentState::Pending => "pending".to_owned(),
                DeploymentState::Active => "active".to_owned(),
                DeploymentState::Superseded => "superseded".to_owned(),
            };
            println!(
                "{:<8} {:<10} {:<20} {:<24} {}",
                at.version,
                state,
                at.created_at.to_string(),
                at.created_by.to_string(),
                at.message.clone().unwrap_or_default()
            );
        }
        Ok::<(), Error>(())
    })
}

fn get(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut version_arg = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Value(value) => version_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let version_text = version_arg.ok_or_else(|| Usage::new("a deployment version is required"))?;
    let version = DeploymentVersion::from_str(&version_text).map_err(|error| error.to_string())?;
    with_tenant(async |client, tenant| {
        let detail = client
            .get_deployment(DeploymentPath {
                tenant: tenant.clone(),
                version,
            })
            .await?;
        print_detail(&detail);
        Ok::<(), Error>(())
    })
}

fn print_detail(detail: &DeploymentDetail) {
    let deployment = &detail.deployment;
    println!("Version:    {}", deployment.version);
    println!(
        "State:      {}",
        match deployment.state {
            DeploymentState::Pending => "pending",
            DeploymentState::Active => "active",
            DeploymentState::Superseded => "superseded",
        }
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
    if let Some(message) = &deployment.message {
        println!("Message:    {message}");
    }
    if !deployment.activations.is_empty() {
        println!("Activations:");
        for activation in &deployment.activations {
            println!("  {}  by {}", activation.activated_at, activation.actor);
        }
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

fn approve(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut version_arg = None;
    let mut force = false;
    let mut yes = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
            }
            Long("force") => force = true,
            Short('y') | Long("yes") => yes = true,
            Value(value) => version_arg = Some(value.string()?),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        let version = match version_arg.clone() {
            Some(text) => DeploymentVersion::from_str(&text).map_err(|e| e.to_string())?,
            None => deployment::latest_pending(client, tenant)
                .await?
                .ok_or_else(|| crate::error::msg("no pending deployment to approve".to_owned()))?,
        };
        if !yes {
            let question = if force {
                format!("Approve deployment v{version} with --force?")
            } else {
                format!("Approve deployment v{version} and make it active?")
            };
            if !prompt::confirm(&question, true, "--yes")? {
                println!("Cancelled.");
                return Ok(());
            }
        }
        let deployment = match client
            .approve_deployment(
                DeploymentPath {
                    tenant: tenant.clone(),
                    version,
                },
                ApproveDeploymentRequest {
                    force: force.then_some(true),
                },
            )
            .await
        {
            Ok(deployment) => deployment,
            Err(CallError::Api(failure))
                if matches!(
                    failure.error,
                    mttx_api::ApproveDeploymentError::UnacknowledgedWarnings { .. }
                ) =>
            {
                print_warnings(failure.error.issues());
                return Err(crate::error::msg(format!(
                    "deployment v{version} has warnings; approve with `--force` to acknowledge them"
                )));
            }
            Err(error) => {
                return Err(crate::error::client(mttx_client::Error::from(error)));
            }
        };
        println!("Approved deployment v{}", deployment.version);
        if !deployment.warnings.is_empty() {
            print_warnings(&deployment.warnings);
        }
        Ok::<(), Error>(())
    })
}

fn export(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut jobs = None;
    let mut positionals: Vec<String> = Vec::new();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(());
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
        return Err(Usage::new("usage: mttx deployment export <version> <dir>").into());
    }
    let version =
        DeploymentVersion::from_str(&positionals[0]).map_err(|error| error.to_string())?;
    let directory = PathBuf::from(&positionals[1]);
    let _ = default_jobs(jobs)?;

    with_tenant(async |client, tenant| {
        deployment::export(client, tenant, version, &directory).await?;
        println!("Exported deployment v{version} to {}", directory.display());
        Ok::<(), Error>(())
    })
}
