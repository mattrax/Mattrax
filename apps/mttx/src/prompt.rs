//! Terminal prompts and small shell helpers.

use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};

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

pub fn confirm(prompt: &str, default: bool, skip_flag: &str) -> Result<bool, String> {
    if !stdin_is_terminal() {
        return Err(format!(
            "{prompt} Cannot ask without a terminal; pass {skip_flag} to proceed"
        ));
    }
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
pub fn read_stdin() -> Result<String, String> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("could not read stdin: {error}"))?;
    Ok(input)
}
