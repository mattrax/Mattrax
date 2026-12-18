use crate::error::not_implemented;
pub use crate::error::{Error, Reported, Result, Usage};
pub use crate::prompt;
pub use crate::signin;
use lexopt::prelude::*;
pub use mttx_client::Client;
pub use mttx_client::config as config_file;
pub use mttx_client::{CLOUD_URL, Credentials};
pub use mttx_domain::TenantId;
mod apple;
mod auth;
mod deployment;
mod devices;
mod enrollment;
mod groups;
mod init;
mod policies;
mod secret;
mod tenant;
mod validate;
mod version;
pub use version::print_version;
pub struct Action {
    pub name: &'static str,
    pub about: &'static str,
    pub usage: &'static str,
    pub run: ActionFn,
}
macro_rules! actions {
    ($($name:ident = ($n:expr, $a:expr, $u:expr, $r:expr)),* $(,)?) => {
        $(const $name: Action = $crate::commands::action($n, $a, $u, $r);)*
    };
}
pub(crate) use actions;
pub type ActionFn = fn(Cli<'_>) -> Result<()>;
pub struct Cli<'a> {
    pub parser: &'a mut lexopt::Parser,
    pub action: &'static Action,
}
impl Cli<'_> {
    pub fn args<T: Default>(
        &mut self,
        options: &[OptionSpec<T>],
        positional: Option<fn(&mut T, String) -> Result<()>>,
    ) -> Result<Option<T>> {
        parse_args(self.parser, self.action, options, positional)
    }
    pub fn no_args(&mut self) -> Result<bool> {
        no_args(self.parser, self.action)
    }
    pub fn positionals(
        &mut self,
        max: usize,
        missing: Option<&str>,
    ) -> Result<Option<Vec<String>>> {
        positionals(self.parser, self.action, max, missing)
    }
    pub fn one_positional(&mut self, missing: &str) -> Result<Option<String>> {
        one_positional(self.parser, self.action, missing)
    }
    pub fn stub(self, label: &'static str) -> Result<()> {
        stub(self.parser, self.action, label)
    }
}
pub type RunFn = fn(&mut lexopt::Parser) -> Result<()>;
pub struct Command {
    pub name: &'static str,
    pub about: &'static str,
    pub actions: &'static [Action],
    pub run: Option<RunFn>,
}
pub const fn action(
    name: &'static str,
    about: &'static str,
    usage: &'static str,
    run: ActionFn,
) -> Action {
    Action {
        name,
        about,
        usage,
        run,
    }
}
pub const fn command(
    name: &'static str,
    about: &'static str,
    actions: &'static [Action],
) -> Command {
    Command {
        name,
        about,
        actions,
        run: None,
    }
}
pub const fn command_run(name: &'static str, about: &'static str, run: RunFn) -> Command {
    Command {
        name,
        about,
        actions: &[],
        run: Some(run),
    }
}
pub fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start async runtime: {error}").into())
}
pub fn block_on<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    runtime()?.block_on(future)
}
pub fn with_client<T>(
    run: impl AsyncFnOnce(&mut Client, &config_file::Metadata) -> Result<T>,
) -> Result<T> {
    let metadata = config_file::load_metadata()?;
    block_on(async {
        let mut client = Client::new(&metadata.server_url())?;
        run(&mut client, &metadata).await
    })
}
pub fn with_tenant<T>(run: impl AsyncFnOnce(&mut Client, &TenantId) -> Result<T>) -> Result<T> {
    with_client(async |client, metadata| {
        let tenant = metadata.tenant_id()?;
        run(client, &tenant).await
    })
}
pub fn resolve_config(path: &std::path::Path) -> Result<mttx_config::Resolved> {
    mttx_config::resolve(path).map_err(|diagnostics| Reported(diagnostics.render()).into())
}
pub fn print_config_warnings(resolved: &mttx_config::Resolved) {
    if !resolved.warnings.is_empty() {
        eprintln!(
            "{}",
            mttx_config::Diagnostics::from_parts(
                resolved.warnings.clone(),
                resolved.sources.clone()
            )
            .render()
        );
    }
}
pub fn server_url(resolved: &mttx_config::Resolved) -> String {
    let tenant = &resolved.config.tenant;
    tenant
        .server
        .clone()
        .unwrap_or_else(|| CLOUD_URL.to_owned())
}
pub fn with_metadata<T>(
    run: impl AsyncFnOnce(&mut Client, &config_file::Metadata) -> Result<T>,
) -> Result<T> {
    with_client(run)
}
pub struct OptionSpec<T> {
    short: Option<char>,
    long: &'static str,
    apply: Apply<T>,
}
enum Apply<T> {
    Flag(fn(&mut T)),
    Value(fn(&mut T, String) -> Result<()>),
}
pub fn flag<T>(short: Option<char>, long: &'static str, set: fn(&mut T)) -> OptionSpec<T> {
    OptionSpec {
        short,
        long,
        apply: Apply::Flag(set),
    }
}
pub fn option<T>(
    short: Option<char>,
    long: &'static str,
    set: fn(&mut T, String) -> Result<()>,
) -> OptionSpec<T> {
    OptionSpec {
        short,
        long,
        apply: Apply::Value(set),
    }
}
pub fn parse_args<T: Default>(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    options: &[OptionSpec<T>],
    positional: Option<fn(&mut T, String) -> Result<()>>,
) -> Result<Option<T>> {
    let mut state = T::default();
    while let Some(arg) = parser.next()? {
        if matches!(arg, Short('h') | Long("help")) {
            print_action_help(action);
            return Ok(None);
        }
        match arg {
            Value(value) => match positional {
                Some(set) => set(&mut state, value.string()?)?,
                None => return Err(Usage::unexpected(Value(value)).into()),
            },
            arg => {
                let spec = options.iter().find(|spec| match arg {
                    Short(short) => spec.short == Some(short),
                    Long(long) => spec.long == long,
                    Value(_) => false,
                });
                let Some(spec) = spec else {
                    return Err(Usage::unexpected(arg).into());
                };
                match spec.apply {
                    Apply::Flag(set) => set(&mut state),
                    Apply::Value(set) => set(&mut state, parser.value()?.string()?)?,
                }
            }
        }
    }
    Ok(Some(state))
}
pub fn no_args(parser: &mut lexopt::Parser, action: &'static Action) -> Result<bool> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_action_help(action);
            Ok(false)
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Ok(true),
    }
}
pub fn positionals(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    max: usize,
    missing: Option<&str>,
) -> Result<Option<Vec<String>>> {
    let mut values = Vec::new();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_action_help(action);
                return Ok(None);
            }
            Value(value) => {
                if values.len() >= max {
                    return Err(Usage::new("unexpected extra argument").into());
                }
                values.push(value.string()?);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    if values.is_empty()
        && let Some(missing) = missing
    {
        return Err(Usage::new(missing).into());
    }
    Ok(Some(values))
}
pub fn one_positional(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    missing: &str,
) -> Result<Option<String>> {
    Ok(positionals(parser, action, 1, Some(missing))?.and_then(|mut values| values.pop()))
}
pub fn parse_u32(value: &str, name: &str) -> Result<u32> {
    value
        .parse::<u32>()
        .map_err(|error| Usage::new(format!("invalid {name}: {error}")).into())
}
pub fn parse_tenant(value: &str) -> Result<TenantId> {
    TenantId::parse(value).map_err(|error| error.to_string().into())
}
const COMMANDS: &[Command] = &[
    apple::COMMAND,
    auth::COMMAND,
    init::COMMAND,
    validate::COMMAND,
    deployment::COMMAND,
    secret::COMMAND,
    tenant::COMMAND,
    devices::COMMAND,
    policies::COMMAND,
    groups::COMMAND,
    enrollment::COMMAND,
    version::COMMAND,
];
pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.name == name)
}
pub fn command_names() -> String {
    COMMANDS
        .iter()
        .map(|command| command.name)
        .collect::<Vec<_>>()
        .join(", ")
}
pub fn run(command: &'static Command, parser: &mut lexopt::Parser) -> Result<()> {
    if let Some(run) = command.run {
        return run(parser);
    }
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_command_help(command);
            Ok(())
        }
        Some(Value(name)) => {
            let name = name.to_string_lossy();
            let Some(action) = command
                .actions
                .iter()
                .find(|action| action.name == name.as_ref())
            else {
                return Err(Usage::new(format!(
                    "unknown subcommand '{name}' for '{}'; expected one of: {}",
                    command.name,
                    action_names(command)
                ))
                .into());
            };
            (action.run)(Cli { parser, action })
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Err(Usage::new(format!(
            "'{}' requires a subcommand; expected one of: {}",
            command.name,
            action_names(command)
        ))
        .into()),
    }
}
pub fn stub(
    parser: &mut lexopt::Parser,
    action: &'static Action,
    label: &'static str,
) -> Result<()> {
    match parser.next()? {
        Some(Short('h') | Long("help")) => {
            print_action_help(action);
            Ok(())
        }
        Some(arg) => Err(Usage::unexpected(arg).into()),
        None => Err(not_implemented(label)),
    }
}
pub fn print_root_help() {
    println!(
        "Usage: mttx <command> [options]\n\nManage Mattrax Cloud or a self-hosted Mattrax deployment from the terminal.\n\nCommands:"
    );
    print_rows(COMMANDS.iter().map(|command| (command.name, command.about)));
    println!("\nOptions:");
    print_rows([
        ("-h, --help", "Print help"),
        ("-V, --version", "Print the CLI version"),
    ]);
    println!("\nRun 'mttx <command> --help' for more information on a command.");
}
pub fn print_command_help(command: &'static Command) {
    if command.actions.is_empty() {
        println!("Usage: mttx {}\n\n{}", command.name, command.about);
        return;
    }
    println!(
        "Usage: mttx {} <action>\n\n{}\n\nActions:",
        command.name, command.about
    );
    print_rows(
        command
            .actions
            .iter()
            .map(|action| (action.name, action.about)),
    );
    println!(
        "\nRun 'mttx {} <action> --help' for more information on an action.",
        command.name
    );
}
pub fn print_action_help(action: &Action) {
    println!("Usage: {}\n\n{}", action.usage, action.about);
}
fn action_names(command: &Command) -> String {
    command
        .actions
        .iter()
        .map(|action| action.name)
        .collect::<Vec<_>>()
        .join(", ")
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
