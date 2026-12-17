//! `mttx deployment ...`: create, inspect, approve and export deployments.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use lexopt::prelude::*;
use mttx_config::AssetFile;
use mttx_domain::{
    DeploymentDetail, DeploymentStatus, DeploymentVersion, SecretName, Sha256, TenantId,
};

use super::{Action, Command, print_action_help};
use crate::client::{CLOUD_URL, Client};
use crate::config_file;
use crate::error::{Error, Reported, Usage};
use crate::prompt;
use crate::transfer;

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
        .or_else(|| env::var("MTTX_UPLOAD_JOBS").ok().and_then(|v| v.parse().ok()))
        .unwrap_or(8)
        .clamp(1, 64)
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
        // Validate secrets before uploading anything.
        let known = client
            .list_secrets(&tenant)
            .await?
            .items
            .into_iter()
            .map(|secret| secret.name)
            .collect::<Vec<SecretName>>();
        let diagnostics = resolved.check_secrets(&known);
        if !diagnostics.is_empty() {
            return Err(Reported(diagnostics.render()).into());
        }

        transfer::upload_assets(&mut client, &tenant, &resolved.asset_paths, jobs).await?;
        let deployment = client
            .create_deployment(&tenant, resolved.config, message)
            .await?;
        println!(
            "Created deployment v{} (pending approval)",
            deployment.version
        );
        Ok::<(), Error>(())
    })
}

fn list(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    while let Some(arg) = parser.next()? {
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
        let mut cursor = None;
        let mut active = None;
        let mut rows = Vec::new();
        #[allow(unused_assignments)]
        loop {
            let page = client.list_deployments(&tenant, Some(100), cursor).await?;
            active = page.active;
            rows.extend(page.items);
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        if rows.is_empty() {
            println!("No deployments.");
            return Ok(());
        }
        println!(
            "{:<8} {:<10} {:<8} {:<20} {:<24} {}",
            "VERSION", "STATUS", "ACTIVE", "CREATED", "BY", "MESSAGE"
        );
        for deployment in rows {
            let status = match deployment.status {
                DeploymentStatus::Pending
                    if deployment.base != active => "stale".to_owned(),
                DeploymentStatus::Pending => "pending".to_owned(),
                DeploymentStatus::Approved => "approved".to_owned(),
            };
            println!(
                "{:<8} {:<10} {:<8} {:<20} {:<24} {}",
                deployment.version,
                status,
                if deployment.active { "*" } else { "" },
                deployment.created_at.to_string(),
                deployment.created_by.to_string(),
                deployment.message.unwrap_or_default()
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
    println!("Active:     {}", if deployment.active { "yes" } else { "no" });
    println!(
        "Base:       {}",
        deployment
            .base
            .map(|version| version.to_string())
            .unwrap_or_else(|| "none".to_owned())
    );
    println!("Created:    {} by {}", deployment.created_at, deployment.created_by);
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
            None => {
                let list = client.list_deployments(&tenant, Some(100), None).await?;
                list.items
                    .into_iter()
                    .filter(|deployment| deployment.status == DeploymentStatus::Pending)
                    .map(|deployment| deployment.version)
                    .max()
                    .ok_or_else(|| crate::error::msg("no pending deployment to approve".to_owned()))?
            }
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
        let deployment = client.approve_deployment(&tenant, version, force).await?;
        println!("Approved deployment v{}", deployment.version);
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
        return Err(Usage::new(
            "usage: mttx deployment export [--tenant <id>] <version> <dir>",
        )
        .into());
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
            .ok_or_else(|| crate::error::msg("no configuration found; pass --tenant <id>".to_owned()))?
            .tenant_id()?,
    };
    let server = metadata
        .as_ref()
        .map(|metadata| metadata.server_url())
        .unwrap_or_else(|| CLOUD_URL.to_owned());

    runtime()?.block_on(async {
        let mut client = Client::new(&server)?;
        let config = client.get_deployment_config(&tenant, version).await?;
        let value = serde_json::to_value(&config)
            .map_err(|error| crate::error::msg(format!("could not encode config: {error}")))?;
        let mut assets: BTreeMap<Sha256, AssetFile> = BTreeMap::new();
        collect_assets(&value, &mut assets);

        fs::create_dir_all(&directory).map_err(|error| {
            crate::error::msg(format!(
                "could not create '{}': {error}",
                directory.display()
            ))
        })?;

        let hashes: Vec<Sha256> = assets.keys().cloned().collect();
        let downloads = if hashes.is_empty() {
            BTreeMap::new()
        } else {
            let response = client.create_file_downloads(&tenant, hashes).await?;
            response
                .downloads
                .into_iter()
                .map(|download| (download.sha256, download.url))
                .collect::<BTreeMap<_, _>>()
        };

        let http = client.http().clone();
        let mut relative_paths: BTreeMap<Sha256, String> = BTreeMap::new();
        for (sha, file) in &assets {
            let extension = Path::new(&file.name)
                .extension()
                .and_then(|ext| ext.to_str())
                .filter(|ext| !ext.is_empty());
            let filename = match extension {
                Some(ext) => format!("{sha}.{ext}"),
                None => sha.to_string(),
            };
            let relative = format!("files/{filename}");
            let destination = directory.join(&relative);
            let url = downloads.get(sha).ok_or_else(|| {
                crate::error::msg(format!("server did not return a download URL for {sha}"))
            })?;
            transfer::download_file(&http, url, &destination, sha).await?;
            relative_paths.insert(sha.clone(), relative);
        }

        let rewritten = rewrite_asset_refs(value, &relative_paths);
        let config_path = directory.join("mattrax.json");
        let text = serde_json::to_string_pretty(&rewritten)
            .map_err(|error| crate::error::msg(format!("could not encode config: {error}")))?;
        fs::write(&config_path, format!("{text}\n")).map_err(|error| {
            crate::error::msg(format!(
                "could not write '{}': {error}",
                config_path.display()
            ))
        })?;
        println!("Exported deployment v{version} to {}", directory.display());
        Ok::<(), Error>(())
    })
}

fn collect_assets(value: &serde_json::Value, assets: &mut BTreeMap<Sha256, AssetFile>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Object(file)) = map.get("$file")
                && let Ok(asset) = serde_json::from_value::<AssetFile>(
                    serde_json::Value::Object(file.clone()),
                )
                && !assets.contains_key(&asset.sha256)
            {
                assets.insert(asset.sha256.clone(), asset);
            }
            for child in map.values() {
                collect_assets(child, assets);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_assets(item, assets);
            }
        }
        _ => {}
    }
}

fn rewrite_asset_refs(
    value: serde_json::Value,
    paths: &BTreeMap<Sha256, String>,
) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            if map.len() == 1
                && let Some(serde_json::Value::Object(file)) = map.get("$file")
                && let Some(sha) = file.get("sha256").and_then(serde_json::Value::as_str)
                && let Ok(sha) = Sha256::from_hex(sha)
                && let Some(relative) = paths.get(&sha)
            {
                let mut rewritten = serde_json::Map::new();
                rewritten.insert(
                    "$file".to_owned(),
                    serde_json::Value::String(relative.clone()),
                );
                return serde_json::Value::Object(rewritten);
            }
            serde_json::Value::Object(
                map.into_iter()
                    .map(|(key, value)| (key, rewrite_asset_refs(value, paths)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .into_iter()
                .map(|item| rewrite_asset_refs(item, paths))
                .collect(),
        ),
        other => other,
    }
}

