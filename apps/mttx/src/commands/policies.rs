use super::*;
pub const COMMAND: Command = command(
    "policies",
    "Portable policy documents and idempotent apply",
    &[LIST, GET, EXPORT, APPLY, VALIDATE],
);
actions! {
    LIST = ("list", "List policies", "mttx policies list", |cli| cli.stub("policies list")),
    GET = ("get", "Show one policy", "mttx policies get <id>", |cli| cli.stub("policies get")),
    EXPORT = ("export", "Export policies as a portable document", "mttx policies export [-o <file>]", |cli| cli.stub("policies export")),
    APPLY = ("apply", "Apply a portable policy document", "mttx policies apply [--dry-run] <file>", |cli| cli.stub("policies apply")),
    VALIDATE = ("validate", "Validate a portable policy document", "mttx policies validate [--kind profile|declaration|certificate] <file>", validate),
}
fn validate(mut cli: Cli<'_>) -> Result<()> {
    let Some(text) = cli.one_positional("a policy file is required")? else {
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
