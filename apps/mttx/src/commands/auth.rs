use super::*;
use mttx_client::auth;
pub const COMMAND: Command = command(
    "auth",
    "Store, remove or inspect the token and server",
    &[LOGIN, LOGOUT, STATUS],
);
actions! {
    LOGIN = ("login", "Sign in to a Mattrax server", "mttx auth login [--server <url>] [--device]", login),
    LOGOUT = ("logout", "Remove stored credentials for a server", "mttx auth logout [--server <url>]", logout),
    STATUS = ("status", "Show the signed-in account and accessible tenants", "mttx auth status [--server <url>]", status),
}
fn server_from(args: Option<String>) -> Result<String> {
    Ok(match args {
        Some(server) => server,
        None => config_file::load_metadata()?.server_url(),
    })
}
fn parse_server_option(cli: &mut Cli<'_>) -> Result<Option<Option<String>>> {
    #[derive(Default)]
    struct Args {
        server: Option<String>,
    }
    let options: &[OptionSpec<Args>] = &[
        option(None, "server", |o, v| Ok(o.server = Some(v))),
        option(None, "url", |o, v| Ok(o.server = Some(v))),
    ];
    Ok(cli.args(options, None)?.map(|args| args.server))
}
fn login(mut cli: Cli<'_>) -> Result<()> {
    #[derive(Default)]
    struct LoginArgs {
        server: Option<String>,
        device: bool,
    }
    let options: &[OptionSpec<LoginArgs>] = &[
        option(None, "server", |o, v| Ok(o.server = Some(v))),
        option(None, "url", |o, v| Ok(o.server = Some(v))),
        flag(None, "device", |o| o.device = true),
    ];
    let Some(args) = cli.args(options, None)? else {
        return Ok(());
    };
    let server = server_from(args.server)?;
    block_on(async {
        let credential = signin::sign_in(&server, args.device).await?;
        let email = credential.email().clone();
        let key = auth::save_credential(&server, credential)?;
        println!("Signed in to {key} as {email}");
        if let Ok(metadata) = config_file::load_metadata()
            && let Some(tenant_id) = metadata.tenant_id
        {
            let mut client = Client::new(&key)?;
            match client.list_tenants(false).await {
                Ok(list) if !list.items.iter().any(|tenant| tenant.id == tenant_id) => eprintln!(
                    "warning: tenant {tenant_id} from the configuration is not accessible with this account"
                ),
                Ok(_) => {}
                Err(error) => eprintln!("warning: could not check accessible tenants: {error}"),
            }
        }
        Ok(())
    })
}
fn logout(mut cli: Cli<'_>) -> Result<()> {
    let Some(server_arg) = parse_server_option(&mut cli)? else {
        return Ok(());
    };
    let server = server_from(server_arg)?;
    block_on(async {
        let outcome = auth::sign_out(&server).await?;
        if !outcome.was_signed_in {
            println!("Not signed in to {}", outcome.server);
            return Ok(());
        }
        if let Some(error) = outcome.logout_error {
            eprintln!("warning: server logout failed: {error}");
        }
        println!("Signed out of {}", outcome.server);
        Ok(())
    })
}
fn status(mut cli: Cli<'_>) -> Result<()> {
    let Some(server_arg) = parse_server_option(&mut cli)? else {
        return Ok(());
    };
    let server = server_from(server_arg)?;
    block_on(async {
        let mut client = Client::new(&server)?;
        let me = client.get_me().await?;
        let tenants = client.list_tenants(false).await?;
        println!(
            "Server: {}\nAccount: {}\nToken: {} ({})",
            client.server(),
            me.account.email,
            me.token.id,
            me.token.expires_at
        );
        if let Some(client_id) = &me.client_id {
            println!("Client: {client_id}");
        }
        println!("Tenants ({}):", tenants.items.len());
        for tenant in tenants.items {
            let active = tenant
                .active_deployment
                .map(|version| format!("active v{version}"))
                .unwrap_or_else(|| "no active deployment".to_owned());
            println!("  {}  {}  ({active})", tenant.id, tenant.name);
        }
        Ok(())
    })
}
