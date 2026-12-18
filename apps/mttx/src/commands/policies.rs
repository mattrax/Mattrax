use super::{Action, Command, action, command, one_positional, stub};
use crate::error::{Error, Reported};
pub const COMMAND: Command = command(
    "policies",
    "Portable policy documents and idempotent apply",
    &[LIST, GET, EXPORT, APPLY, VALIDATE],
);
const LIST: Action = action("list", "List policies", "mttx policies list", |p, a| {
    stub(p, a, "policies list")
});
const GET: Action = action(
    "get",
    "Show one policy",
    "mttx policies get <id>",
    |p, a| stub(p, a, "policies get"),
);
const EXPORT: Action = action(
    "export",
    "Export policies as a portable document",
    "mttx policies export [-o <file>]",
    |p, a| stub(p, a, "policies export"),
);
const APPLY: Action = action(
    "apply",
    "Apply a portable policy document",
    "mttx policies apply [--dry-run] <file>",
    |p, a| stub(p, a, "policies apply"),
);
const VALIDATE: Action = action(
    "validate",
    "Validate a portable policy document",
    "mttx policies validate [--kind profile|declaration|certificate] <file>",
    validate,
);
fn validate(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    let Some(text) = one_positional(parser, action, "a policy file is required")? else {
        return Ok(());
    };
    let file = std::path::PathBuf::from(text);
    let text = std::fs::read_to_string(&file)
        .map_err(|error| format!("could not read '{}': {error}", file.display()))?;
    let json = file
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    let document = android_dm_policy::PolicyDocument::parse(&text, json)
        .map_err(|issue| format!("{}: {}", file.display(), issue.message))?;
    match document.validate() {
        Ok(validated) => {
            println!(
                "Policy {} is valid ({} setting(s), token {})",
                file.display(),
                validated.settings.len(),
                validated.token
            );
            Ok(())
        }
        Err(issues) => Err(Reported(
            issues
                .into_iter()
                .map(|issue| format!("{} {}: {}\n", issue.code, issue.pointer, issue.message))
                .collect(),
        )
        .into()),
    }
}
