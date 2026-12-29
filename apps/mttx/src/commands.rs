//! The command tree.
//!
//! Every command, group and action is a [`Node`]. A [`Kind::Group`] hands its
//! first argument to the child it names, and a [`Kind::Leaf`] parses its own
//! arguments. Dispatch, `--help` and the errors for a missing or unknown child
//! all come from [`run`] and [`print_help`], so adding a command is a new file
//! plus one entry in `COMMANDS`.
//!
//! Leaves take the parser plus their own [`Node`] (for `--help`), which keeps
//! every command's arguments local to its file.

use std::ffi::OsString;
use std::iter::once;
use std::path::Path;

use lexopt::prelude::*;
use mttx_client::{CLOUD_URL, Client, normalise_server, select};
use mttx_config::{PolicyPlatform, Resolved, ResolvedConfig};
use mttx_domain::TenantId;

use crate::error::{Error, Reported, Usage};

mod admin;
mod auth;
mod authoring;
mod fleet;

/// An entry in the command tree: a top-level command, a group of subcommands,
/// or an action.
pub struct Node {
    pub name: &'static str,
    pub about: &'static str,
    /// Full invocation including flags, shown by `--help`.
    pub usage: &'static str,
    pub kind: Kind,
}

pub enum Kind {
    /// Parses its own arguments.
    Leaf(RunFn),
    /// Hands its first argument to the child with that name. `default` runs
    /// with every argument when no argument names a child.
    Group {
        children: &'static [Node],
        default: Option<&'static Node>,
    },
}

/// Parses a leaf's arguments. `node` is the leaf's own entry, for `--help`.
pub type RunFn = fn(&mut lexopt::Parser, &'static Node) -> Result<(), Error>;

/// Every top-level command, in help order.
const COMMANDS: &[Node] = &[
    fleet::apple::COMMAND,
    auth::COMMAND,
    auth::SETUP_SECRET,
    authoring::init::COMMAND,
    authoring::validate::COMMAND,
    fleet::deployment::COMMAND,
    admin::secret::COMMAND,
    admin::services::COMMAND,
    admin::tenants::COMMAND,
    admin::tenant::COMMAND,
    admin::domains::COMMAND,
    fleet::devices::COMMAND,
    admin::audit::COMMAND,
    authoring::policies::COMMAND,
    authoring::definitions::COMMAND,
    VERSION,
];

/// The root of the tree. Every command line is dispatched through it.
pub const ROOT: Node = Node {
    name: "mttx",
    about: "Manage Mattrax Cloud or a self-hosted Mattrax deployment from the terminal.",
    usage: "mttx <command> [options]",
    kind: Kind::Group {
        children: COMMANDS,
        default: None,
    },
};

/// Runs `node`. `parser` is positioned after the node's own name.
pub fn run(node: &'static Node, parser: &mut lexopt::Parser) -> Result<(), Error> {
    let (children, default) = match node.kind {
        Kind::Leaf(function) => return function(parser, node),
        Kind::Group { children, default } => (children, default),
    };
    let rest: Vec<OsString> = parser.raw_args()?.collect();
    let named = rest.first().and_then(|word| {
        children
            .iter()
            .find(|child| word.as_os_str() == child.name)
            .map(|child| (child, &rest[1..]))
    });
    let Some((child, args)) = named.or_else(|| default.map(|child| (child, &rest[..]))) else {
        return match rest.first() {
            Some(word) if word == "-h" || word == "--help" => {
                print_help(node);
                Ok(())
            }
            Some(word) => Err(Usage::new(format!(
                "unknown subcommand '{}' for '{}'; expected one of: {}",
                word.to_string_lossy(),
                node.name,
                names(children)
            ))
            .into()),
            None => Err(Usage::new(format!(
                "'{}' requires a subcommand; expected one of: {}",
                node.name,
                names(children)
            ))
            .into()),
        };
    };
    let mut parser =
        lexopt::Parser::from_iter(once(OsString::from(child.name)).chain(args.iter().cloned()));
    run(child, &mut parser)
}

fn names(children: &[Node]) -> String {
    children
        .iter()
        .map(|child| child.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Run a future to completion on a fresh single-threaded runtime.
pub fn block_on<T>(future: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}"))?
        .block_on(future)
}

/// Whether the configuration manages Apple devices and so needs an APNs certificate.
pub fn uses_apple(config: &ResolvedConfig) -> bool {
    config.has_policies(PolicyPlatform::Apple)
        || config
            .tenant
            .apple
            .as_ref()
            .is_some_and(|apple| apple.enrollment.is_some())
}

/// The configuration file the command acts on and its resolved contents.
/// Diagnostics are rendered on failure.
pub fn selected_config() -> Result<(std::path::PathBuf, Resolved), Error> {
    let path = crate::host::config_path()?.ok_or_else(|| {
        crate::error::msg(
            "no mattrax configuration found (expected mattrax.yaml or mattrax.json in this directory or a parent); pass --config <path>".to_owned(),
        )
    })?;
    let resolved = resolve_config(&path)?;
    Ok((path, resolved))
}

/// The selected configuration with its definition sources attached. With `offline`, sources
/// come from the cache only.
pub fn selected_config_with_definitions(
    offline: bool,
) -> Result<(std::path::PathBuf, Resolved, Vec<mttx_definitions::Source>), Error> {
    let (path, mut resolved) = selected_config()?;
    let context = crate::host::context()?;
    let cache = mttx_client::definitions::cache_dir()?;
    let sources = block_on(async {
        mttx_client::definitions::attach(&context, &mut resolved, &cache, offline)
            .await
            .map_err(crate::error::client)
    })?;
    Ok((path, resolved, sources))
}

/// The tenant a tenant-scoped command acts on and the server it lives on. The
/// configuration is the only source of both: `tenant.id` and `tenant.server`.
pub struct Configured {
    pub tenant: TenantId,
    pub server: String,
}

impl Configured {
    /// Fails with the one message every tenant-scoped command shows when the
    /// configuration at `path` does not name a tenant.
    pub fn new(path: &Path, resolved: &Resolved) -> Result<Self, Error> {
        let tenant = resolved.config.tenant.id.clone().ok_or_else(|| {
            crate::error::msg(format!(
                "{} does not set `tenant.id`; run `mttx init` or add it",
                path.display()
            ))
        })?;
        Ok(Self {
            tenant,
            server: configured_server(resolved),
        })
    }
}

/// Runs `run` with a client for the tenant the selected configuration names.
pub fn with_tenant<T>(
    run: impl AsyncFn(&mut Client, &TenantId) -> Result<T, Error>,
) -> Result<T, Error> {
    let (path, resolved) = selected_config()?;
    let Configured { tenant, server } = Configured::new(&path, &resolved)?;
    block_on(signed_in(&server, &tenant, true, async |client| {
        run(client, &tenant).await
    }))
}

/// The server a tenantless command talks to: `--server` when given, else the
/// configuration's server, else Mattrax Cloud when there is no configuration.
pub fn target_server(server: Option<String>) -> Result<String, Error> {
    if let Some(server) = server {
        return Ok(normalise_server(&server));
    }
    match crate::host::config_path()? {
        Some(path) => Ok(configured_server(&resolve_config(&path)?)),
        None => Ok(CLOUD_URL.to_owned()),
    }
}

/// A client for `tenant` on `server` with the credential `mttx` chooses: a
/// stored session through one of the tenant's providers, else the Mattrax
/// account.
pub async fn tenant_client(server: &str, tenant: &TenantId) -> Result<Client, Error> {
    let context = crate::host::context()?;
    select::tenant_client(&context, server, tenant)
        .await
        .map_err(crate::error::client)
}

/// Runs `run` as the credential [`tenant_client`] chooses. When its session
/// has expired, the Mattrax account's sign-in is renewed; any
/// other session is removed and, when `interactive`, signed in again through
/// the tenant's sign-in options. Then `run` runs once more. Any other failure
/// is returned as it is.
pub async fn signed_in<T>(
    server: &str,
    tenant: &TenantId,
    interactive: bool,
    run: impl AsyncFn(&mut Client) -> Result<T, Error>,
) -> Result<T, Error> {
    let context = crate::host::context()?;
    let mut client = tenant_client(server, tenant).await?;
    match run(&mut client).await {
        Err(error) if is_session_expired(&error) => {
            if let Some(mut fresh) = select::renew(&context, &client)
                .await
                .map_err(crate::error::client)?
            {
                return run(&mut fresh).await;
            }
            let Some((identity, _)) = client.stored() else {
                return Err(error);
            };
            mttx_client::sign_out(&context, server, Some(identity))
                .await
                .map_err(crate::error::client)?;
            if !interactive {
                return Err(error);
            }
            eprintln!("Your sign-in to {server} has expired. Signing in again.");
            crate::signin::sign_in_and_store(server, Some(tenant)).await?;
            let mut client = tenant_client(server, tenant).await?;
            run(&mut client).await
        }
        other => other,
    }
}
fn is_session_expired(error: &Error) -> bool {
    matches!(
        error.downcast_ref::<mttx_client::Error>(),
        Some(mttx_client::Error::SessionExpired { .. })
    )
}

/// The server a resolved configuration targets, defaulting to Mattrax Cloud.
fn configured_server(resolved: &Resolved) -> String {
    resolved
        .config
        .tenant
        .server
        .clone()
        .unwrap_or_else(|| CLOUD_URL.to_owned())
}

/// Resolve a configuration, rendering its diagnostics on failure.
pub fn resolve_config(path: &Path) -> Result<Resolved, Error> {
    mttx_config::resolve(path, &crate::host::config_files()?)
        .map_err(|diagnostics| Reported(diagnostics.render()).into())
}

/// Print a resolved configuration's warnings to stderr.
pub fn print_config_warnings(resolved: &Resolved) {
    if !resolved.warnings.is_empty() {
        let warnings = mttx_config::Diagnostics::from_parts(
            resolved.warnings.clone(),
            resolved.sources.clone(),
        );
        eprintln!("{}", warnings.render());
    }
}

/// Read the value of a numeric option such as `--limit`.
pub fn parse_u32(parser: &mut lexopt::Parser, option: &str) -> Result<u32, Error> {
    parser
        .value()?
        .parse::<u32>()
        .map_err(|error| Usage::new(format!("invalid {option}: {error}")).into())
}

/// Parse an action that takes no arguments. Returns false after printing
/// `--help`.
pub fn no_args(parser: &mut lexopt::Parser, action: &'static Node) -> Result<bool, Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_help(action);
            Ok(false)
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Ok(true),
    }
}

/// Parse an action that takes up to `max` positional arguments and no options.
/// Returns None after printing `--help`.
pub fn positionals(
    parser: &mut lexopt::Parser,
    action: &'static Node,
    max: usize,
) -> Result<Option<Vec<String>>, Error> {
    let mut values = Vec::new();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_help(action);
                return Ok(None);
            }
            Value(value) => {
                if values.len() == max {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                values.push(value.string()?);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    Ok(Some(values))
}

pub fn print_root_help() {
    println!("Usage: mttx <command> [options]");
    println!();
    println!("Manage Mattrax Cloud or a self-hosted Mattrax deployment from the terminal.");
    println!();
    println!("Commands:");
    print_rows(COMMANDS.iter().map(|command| (command.name, command.about)));
    println!();
    println!("Options:");
    print_rows([
        (
            "--config <path>",
            "Use this configuration file instead of searching for mattrax.yaml",
        ),
        ("-h, --help", "Print help"),
        ("-V, --version", "Print the CLI version"),
    ]);
    println!();
    println!("Run 'mttx <command> --help' for more information on a command.");
}

/// Prints a node's usage and summary. A group also lists the children it
/// dispatches to.
pub fn print_help(node: &Node) {
    println!("Usage: {}", node.usage);
    println!();
    println!("{}", node.about);
    if let Kind::Group { children, .. } = node.kind {
        println!();
        println!("Actions:");
        print_rows(children.iter().map(|child| (child.name, child.about)));
        println!();
        println!(
            "Run '{} --help' for more information on an action.",
            node.usage
        );
    }
}

fn print_rows<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>) {
    let rows = rows.into_iter().collect::<Vec<_>>();
    let width = rows
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or_default();

    for (name, about) in rows {
        println!("  {name:width$}  {about}");
    }
}

const VERSION: Node = Node {
    name: "version",
    about: "Print the CLI version",
    usage: "mttx version",
    kind: Kind::Leaf(version),
};

fn version(parser: &mut lexopt::Parser, node: &'static Node) -> Result<(), Error> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_help(node);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => {
            print_version();
            Ok(())
        }
    }
}

pub fn print_version() {
    println!("{} {}", env!("CARGO_PKG_NAME"), mttx_version::version!());
}

#[cfg(test)]
mod tests {
    use std::iter::once;

    use super::{Kind, Node, run};
    use crate::error::{Error, is_usage};

    fn drain(parser: &mut lexopt::Parser, _: &'static Node) -> Result<(), Error> {
        while parser.next()?.is_some() {}
        Ok(())
    }

    const LEAF: Node = Node {
        name: "leaf",
        about: "",
        usage: "",
        kind: Kind::Leaf(drain),
    };

    const DEEP: Node = Node {
        name: "deep",
        about: "",
        usage: "",
        kind: Kind::Group {
            children: &[LEAF],
            default: None,
        },
    };

    const DEFAULTED: Node = Node {
        name: "defaulted",
        about: "",
        usage: "",
        kind: Kind::Group {
            children: &[LEAF],
            default: Some(&LEAF),
        },
    };

    const TREE: Node = Node {
        name: "tree",
        about: "",
        usage: "",
        kind: Kind::Group {
            children: &[DEEP, LEAF, DEFAULTED],
            default: None,
        },
    };

    #[tear_pbt::test]
    fn dispatch_never_panics_and_rejections_name_the_accepted_children(arguments: Vec<String>) {
        let mut parser =
            lexopt::Parser::from_iter(once("tree").chain(arguments.iter().map(String::as_str)));
        if let Err(error) = run(&TREE, &mut parser) {
            let message = error.to_string();
            assert!(is_usage(&error), "{message}");
            assert!(
                message.ends_with("expected one of: deep, leaf, defaulted")
                    || message.ends_with("expected one of: leaf"),
                "{message}"
            );
        }
    }
}
