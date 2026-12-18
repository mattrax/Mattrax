use super::*;
use mttx_client::deployment;
use std::env;
use std::path::PathBuf;
pub const COMMAND: Command = command_run("validate", "Resolve and validate the configuration", run);
pub const ACTION: Action = action(
    "validate",
    "Resolve and validate the configuration",
    "mttx validate [--offline] [file]",
    run_action,
);
fn run(parser: &mut lexopt::Parser) -> Result<()> {
    run_action(Cli {
        parser,
        action: &ACTION,
    })
}
fn run_action(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct Args {
        offline: bool,
        file: Option<PathBuf>,
    }
    let options: &[OptionSpec<Args>] = &[flag(None, "offline", |o| o.offline = true)];
    let positional = |o: &mut Args, value: String| {
        if o.file.is_some() {
            return Err(Usage::new(format!("unexpected argument '{value}'")).into());
        }
        o.file = Some(PathBuf::from(value));
        Ok(())
    };
    let Some(args) = cli.args(&options, Some(positional))? else {
        return Ok(());
    };
    let path = match args.file {
        Some(path) => path,
        None => config_file::load_path().map_err(crate::error::msg)?,
    };
    let resolved = resolve_config(&path)?;
    print_config_warnings(&resolved);
    if args.offline {
        println!("warning: --offline: skipping secret checks");
    } else {
        let server = server_url(&resolved);
        let credentials = Credentials::load().map_err(crate::error::msg)?;
        let has_env = env::var("MTTX_TOKEN")
            .map(|token| !token.trim().is_empty())
            .unwrap_or(false);
        let normalised = mttx_client::normalise_server(&server);
        if !has_env && credentials.get(&normalised).is_none() {
            println!("warning: not signed in to {normalised}: skipping secret checks");
        } else if let Some(tenant_id) = resolved.config.tenant.id.clone() {
            let (diagnostics, status_warnings) = block_on(async {
                let mut client = Client::new(&server)?;
                let diagnostics =
                    deployment::check_secrets(&mut client, &tenant_id, &resolved).await?;
                let warnings = if apple::uses_apple(&resolved.config) {
                    match client.get_apple_apns(&tenant_id).await {
                        Ok(status) if status.active.is_none() => vec!["Apple policies and enrollment need an APNs certificate; run `mttx apple apns setup`".to_owned()],
                        Ok(status) => status.warnings,
                        Err(error) => vec![format!("could not check APNs status: {error}")],
                    }
                } else {
                    Vec::new()
                };
                Ok((diagnostics, warnings))
            })?;
            if !diagnostics.is_empty() {
                return Err(Reported(diagnostics.render()).into());
            }
            for warning in status_warnings {
                eprintln!("warning: {warning}");
            }
        } else {
            println!("warning: tenant.id is not set: skipping secret checks");
        }
    }
    println!(
        "Configuration {} is valid ({} asset(s), {} secret reference(s))",
        path.display(),
        resolved.assets.len(),
        resolved.secret_refs.len()
    );
    Ok(())
}
