//! Terminal prompts and small shell helpers.

use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::process::Command;

pub fn stdin_is_terminal() -> bool {
    io::stdin().is_terminal()
}

/// Ask for a line of text, returning the trimmed answer.
pub fn ask(prompt: &str) -> Result<String, String> {
    print!("{prompt}");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|error| format!("could not read input: {error}"))?;
    Ok(line.trim().to_owned())
}

/// Ask a yes/no question, defaulting to `default`.
pub fn confirm(prompt: &str, default: bool) -> Result<bool, String> {
    let suffix = if default { "[Y/n]" } else { "[y/N]" };
    let answer = ask(&format!("{prompt} {suffix} "))?;
    if answer.is_empty() {
        return Ok(default);
    }
    match answer.to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(true),
        "n" | "no" => Ok(false),
        _ => Err(format!("expected yes or no, got '{answer}'")),
    }
}

/// Read a secret value from the terminal without echoing it.
pub fn ask_hidden(prompt: &str) -> Result<String, String> {
    rpassword::prompt_password(prompt).map_err(|error| format!("could not read input: {error}"))
}

/// Run `git config --get <key>`, returning None when unset or unavailable.
pub fn git_config(key: &str) -> Option<String> {
    let output = Command::new("git")
        .args(["config", "--get", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// Read all of stdin as a string.
pub fn read_stdin() -> Result<String, String> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("could not read stdin: {error}"))?;
    Ok(input)
}
