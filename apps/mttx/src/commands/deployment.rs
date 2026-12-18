use super::*;
use mttx_client::deployment;
use mttx_domain::{DeploymentDetail, DeploymentStatus, DeploymentVersion};
use std::env;
use std::path::PathBuf;
use std::str::FromStr;
pub const COMMAND: Command = command(
    "deployment",
    "Stage, inspect, approve and export deployments",
    &[CREATE, LIST, LS, GET, APPROVE, PROMOTE, EXPORT],
);
actions! {
    CREATE = ("create", "Resolve, validate and stage a new deployment", "mttx deployment create [-m <message>] [--jobs <n>]", create),
    LIST = ("list", "List deployments", "mttx deployment list", list),
    LS = ("ls", "List deployments", "mttx deployment ls", list),
    GET = ("get", "Show one deployment", "mttx deployment get <version>", get),
    APPROVE = ("approve", "Approve a pending deployment and make it active", "mttx deployment approve [version] [--force] [--yes]", approve),
    PROMOTE = ("promote", "Promote an approved deployment to active", "mttx deployment promote <version>", promote),
    EXPORT = ("export", "Download a deployment's configuration to a directory", "mttx deployment export [--tenant <id>] <version> <dir>", export),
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
fn parse_jobs(value: &str) -> Result<usize> {
    value
        .parse::<usize>()
        .map_err(|error| Usage::new(format!("invalid --jobs value: {error}")).into())
}
fn client_error(error: mttx_client::Error) -> Error {
    match error {
        mttx_client::Error::Config(diagnostics) => Reported(diagnostics.render()).into(),
        other => other.into(),
    }
}
fn print_warnings(warnings: &[mttx_domain::Issue]) {
    for warning in warnings {
        eprintln!("warning: [{}] {}", warning.code, warning.message);
    }
}
fn create(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        message: Option<String>,
        jobs: Option<usize>,
    }
    let options: &[OptionSpec<Args>] = &[
        option(Some('m'), "message", |o, v| Ok(o.message = Some(v))),
        option(None, "jobs", |o, v| Ok(o.jobs = Some(parse_jobs(&v)?))),
    ];
    let Some(args) = cli.args(options, None)? else {
        return Ok(());
    };
    let jobs = default_jobs(args.jobs);
    let path = config_file::load_path().map_err(crate::error::msg)?;
    let resolved = resolve_config(&path)?;
    print_config_warnings(&resolved);
    let tenant = resolved.config.tenant.id.clone().ok_or_else(|| {
        format!(
            "{} does not set `tenant.id`; run `mttx init` or add it",
            path.display()
        )
    })?;
    let server = server_url(&resolved);
    block_on(async {
        let mut client = Client::new(&server)?;
        if apple::uses_apple(&resolved.config)
            && let Ok(status) = client.get_apple_apns(&tenant).await
        {
            for warning in status.warnings {
                eprintln!("warning: {warning}");
            }
        }
        let deployment = deployment::create(&mut client, &tenant, &resolved, args.message, jobs)
            .await
            .map_err(client_error)?;
        println!(
            "Created deployment v{} (pending approval)",
            deployment.version
        );
        if !deployment.warnings.is_empty() {
            print_warnings(&deployment.warnings);
            let version = deployment.version;
            println!(
                "This deployment has warnings. Approve it with `mttx deployment approve {version} --force` to acknowledge them."
            );
        }
        Ok(())
    })
}
fn list(mut cli: Cli<'_>) -> Result<()> {
    if !cli.no_args()? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let page = deployment::list(&mut *client, tenant).await?;
        let active = page.active;
        if page.items.is_empty() {
            println!("No deployments.");
            return Ok(());
        }
        println!(
            "{:<8} {:<10} {:<8} {:<20} {:<24} MESSAGE",
            "VERSION", "STATUS", "ACTIVE", "CREATED", "BY"
        );
        for at in page.items {
            let status = match at.status {
                DeploymentStatus::Pending if at.base != active => "stale",
                DeploymentStatus::Pending => "pending",
                DeploymentStatus::Approved => "approved",
            };
            let flagged = if at.active { "*" } else { "" };
            let message = at.message.unwrap_or_default();
            println!(
                "{:<8} {status:<10} {flagged:<8} {:<20} {:<24} {message}",
                at.version, at.created_at, at.created_by
            );
        }
        Ok(())
    })
}
fn parse_version_version(arg: Option<String>, missing: &str) -> Result<DeploymentVersion> {
    let text = arg.ok_or_else(|| Usage::new(missing))?;
    DeploymentVersion::from_str(&text).map_err(|error| error.to_string().into())
}
fn get(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        version: Option<String>,
    }
    let positional = |o: &mut Args, v: String| Ok(o.version = Some(v));
    let Some(args) = cli.args(&[], Some(positional))? else {
        return Ok(());
    };
    let version = parse_version_version(args.version, "a deployment version is required")?;
    with_tenant(async |client, tenant| {
        print_detail(&client.get_deployment(tenant, version).await?);
        Ok(())
    })
}
fn print_detail(detail: &DeploymentDetail) {
    let deployment = &detail.deployment;
    let status = match deployment.status {
        DeploymentStatus::Pending => "pending",
        DeploymentStatus::Approved => "approved",
    };
    let active = if deployment.active { "yes" } else { "no" };
    let base = deployment
        .base
        .map(|version| version.to_string())
        .unwrap_or_else(|| "none".to_owned());
    println!("Version:    {}", deployment.version);
    println!("Status:     {status}");
    println!("Active:     {active}");
    println!("Base:       {base}");
    println!(
        "Created:    {} by {}",
        deployment.created_at, deployment.created_by
    );
    if let Some(approved_at) = deployment.approved_at {
        let by = deployment
            .approved_by
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "unknown".to_owned());
        println!("Approved:   {approved_at} by {by}");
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
fn approve(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        version: Option<String>,
        force: bool,
        yes: bool,
    }
    let options: &[OptionSpec<Args>] = &[
        flag(None, "force", |o| o.force = true),
        flag(Some('y'), "yes", |o| o.yes = true),
    ];
    let positional = |o: &mut Args, value: String| Ok(o.version = Some(value));
    let Some(args) = cli.args(options, Some(positional))? else {
        return Ok(());
    };
    let version = args
        .version
        .map(|text| DeploymentVersion::from_str(&text).map_err(|e| e.to_string()))
        .transpose()?;
    with_tenant(async |client, tenant| {
        let version = match version {
            Some(version) => version,
            None => deployment::latest_pending(&mut *client, tenant)
                .await?
                .ok_or_else(|| crate::error::msg("no pending deployment to approve".to_owned()))?,
        };
        if !args.yes {
            let question = if args.force {
                format!("Approve deployment v{version} with --force?")
            } else {
                format!("Approve deployment v{version} and make it active?")
            };
            if !prompt::confirm(&question, true)? {
                println!("Cancelled.");
                return Ok(());
            }
        }
        let deployment = match client.approve_deployment(tenant, version, args.force).await {
            Ok(deployment) => deployment,
            Err(mttx_client::Error::Api(api)) if api.problem.code == "unacknowledged-warnings" => {
                if let Some(warnings) = &api.problem.issues {
                    print_warnings(warnings);
                }
                return Err(crate::error::msg(format!(
                    "deployment v{version} has warnings; approve with `--force` to acknowledge them"
                )));
            }
            Err(error) => return Err(client_error(error)),
        };
        println!("Approved deployment v{}", deployment.version);
        if !deployment.warnings.is_empty() {
            print_warnings(&deployment.warnings);
        }
        Ok(())
    })
}
fn promote(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        version: Option<String>,
    }
    let positional = |o: &mut Args, v: String| Ok(o.version = Some(v));
    let Some(args) = cli.args(&[], Some(positional))? else {
        return Ok(());
    };
    let version = parse_version_version(args.version, "a deployment version is required")?;
    with_tenant(async |client, tenant| {
        let deployment = client.promote_deployment(tenant, version).await?;
        println!("Promoted deployment v{}", deployment.version);
        Ok(())
    })
}
fn export(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        tenant: Option<TenantId>,
        jobs: Option<usize>,
        positionals: Vec<String>,
    }
    let options: &[OptionSpec<Args>] = &[
        option(
            None,
            "tenant",
            |o, v| Ok(o.tenant = Some(parse_tenant(&v)?)),
        ),
        option(None, "jobs", |o, v| Ok(o.jobs = Some(parse_jobs(&v)?))),
    ];
    let positional = |o: &mut Args, v: String| Ok(o.positionals.push(v));
    let Some(args) = cli.args(options, Some(positional))? else {
        return Ok(());
    };
    if args.positionals.len() != 2 {
        return Err(
            Usage::new("usage: mttx deployment export [--tenant <id>] <version> <dir>").into(),
        );
    }
    let version =
        DeploymentVersion::from_str(&args.positionals[0]).map_err(|error| error.to_string())?;
    let directory = PathBuf::from(&args.positionals[1]);
    let _ = default_jobs(args.jobs);
    let metadata = config_file::load_metadata().ok();
    let tenant = match args.tenant {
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
    block_on(async {
        let mut client = Client::new(&server)?;
        deployment::export(&mut client, &tenant, version, &directory).await?;
        println!("Exported deployment v{version} to {}", directory.display());
        Ok(())
    })
}
