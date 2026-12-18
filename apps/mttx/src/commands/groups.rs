use super::*;
pub const COMMAND: Command = command(
    "groups",
    "Group metadata and membership",
    &[LIST, GET, CREATE, APPLY],
);
actions! {
    LIST = ("list", "List groups", "mttx groups list", |cli| cli.stub("groups list")),
    GET = ("get", "Show one group", "mttx groups get <id>", |cli| cli.stub("groups get")),
    CREATE = ("create", "Create a group", "mttx groups create <name>", |cli| cli.stub("groups create")),
    APPLY = ("apply", "Apply group metadata and membership", "mttx groups apply [--dry-run] <file>", |cli| cli.stub("groups apply")),
}
