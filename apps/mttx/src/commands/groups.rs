use super::{Action, Command, action, command, stub};
pub const COMMAND: Command = command(
    "groups",
    "Group metadata and membership",
    &[LIST, GET, CREATE, APPLY],
);
const LIST: Action = action("list", "List groups", "mttx groups list", |p, a| {
    stub(p, a, "groups list")
});
const GET: Action = action("get", "Show one group", "mttx groups get <id>", |p, a| {
    stub(p, a, "groups get")
});
const CREATE: Action = action(
    "create",
    "Create a group",
    "mttx groups create <name>",
    |p, a| stub(p, a, "groups create"),
);
const APPLY: Action = action(
    "apply",
    "Apply group metadata and membership",
    "mttx groups apply [--dry-run] <file>",
    |p, a| stub(p, a, "groups apply"),
);
