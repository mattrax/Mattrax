//! Win32 application execution for the Windows agent.
//!
//! Windows MDM has no CSP that runs an installer, so a Win32 package is handed
//! to the daemon, downloaded, verified and executed here. The decision logic
//! (exit-code classification, detection-rule evaluation, download/verify
//! ordering) is pure and compiled on every host so it can be tested without
//! Windows. Only the probe, fetcher and command runner are platform-specific;
//! off Windows they report Unsupported rather than pretending they ran
//! anything.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Windows Installer "success, reboot required".
pub const REBOOT_REQUIRED_EXIT_CODE: i32 = 3010;

/// Windows Installer "another installation is already in progress".
pub const ANOTHER_INSTALL_IN_PROGRESS_EXIT_CODE: i32 = 1618;

/// How long a command may run before the agent kills it. The server sets a
/// per-command value; this is the ceiling the daemon accepts.
pub const MAX_TIMEOUT_SECONDS: u64 = 4 * 60 * 60;

/// How long a terminated child is given before an unconditional kill.
#[cfg(windows)]
const TERMINATE_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitClass {
    Success,
    RebootRequired,
    /// 1618: another installer owns the mutex; retry after the deferred window.
    RetryableFailure,
    Failure,
}

/// Classify a process exit code against the command's accepted codes.
///
/// A reboot code wins over an accepted success code: 3010 is a success *and*
/// tells the server to expect a reboot, which is more useful than a plain
/// success.
pub fn classify_exit_code(code: i32, success: &[i32], reboot: &[i32]) -> ExitClass {
    if reboot.contains(&code) {
        return ExitClass::RebootRequired;
    }

    if success.contains(&code) {
        return ExitClass::Success;
    }

    if code == ANOTHER_INSTALL_IN_PROGRESS_EXIT_CODE {
        return ExitClass::RetryableFailure;
    }

    ExitClass::Failure
}

/// One detection rule as stored on the installer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionRule {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub value_name: Option<String>,
    #[serde(default)]
    pub product_code: Option<String>,
    #[serde(default)]
    pub exists: Option<bool>,
    #[serde(default)]
    pub equals: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

impl DetectionRule {
    fn description(&self) -> String {
        match self.kind.as_str() {
            "file" => format!("file:{}", self.path.as_deref().unwrap_or("")),
            "registry" => match self.value_name.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => format!("registry:{}\\{}", self.key.as_deref().unwrap_or(""), name),
                None => format!("registry:{}", self.key.as_deref().unwrap_or("")),
            },
            "msi" => format!("msi:{}", self.product_code.as_deref().unwrap_or("")),
            other => format!("{other}:unknown"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectionResult {
    pub rule: String,
    pub detected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Three-valued detection. "Cannot evaluate" is not "absent": an unreadable
/// rule must never let an uninstall delete provenance it did not prove gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionState {
    Present,
    Absent,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectionEvaluation {
    pub state: DetectionState,
    /// Every rule is satisfied. False for Unknown, which is why callers must
    /// branch on state rather than treat this as the only signal.
    pub detected: bool,
    pub version: Option<String>,
    pub results: Vec<DetectionResult>,
}

/// The small platform surface detection needs. Windows queries the file
/// system, reg.exe and the MSI uninstall keys; other hosts return nothing.
pub trait Probe {
    fn file_exists(&self, path: &str) -> bool;
    fn file_version(&self, path: &str) -> Option<String>;
    /// Value data for key/value_name; None when the key or value is absent.
    /// A value_name of None or "" means "does the key exist", which returns an
    /// empty string when it does.
    fn registry_value(&self, key: &str, value_name: Option<&str>) -> Option<String>;
    fn msi_product_installed(&self, product_code: &str) -> bool;
}

fn rule_required(rule: &DetectionRule) -> bool {
    rule.exists.unwrap_or(true)
}

/// Expand %NAME% environment references. A missing variable is Unknown, not
/// an absent file: treating an unset %ProgramFiles% as "not installed" would
/// silently reinstall or, worse, report a successful uninstall.
pub fn expand_env_vars(
    value: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;

    while let Some(start) = rest.find('%') {
        output.push_str(&rest[..start]);

        let after = &rest[start + 1..];

        let Some(end) = after.find('%') else {
            // An unmatched % is literal text, not a variable.
            output.push_str(&rest[start..]);
            return Ok(output);
        };

        let name = &after[..end];

        if name.is_empty() || name.contains('%') {
            output.push_str(&rest[start..start + 1]);
            rest = after;
            continue;
        }

        match lookup(name) {
            Some(expanded) => output.push_str(&expanded),
            None => return Err(format!("The environment variable %{name}% is not set.")),
        }

        rest = &after[end + 1..];
    }

    output.push_str(rest);

    Ok(output)
}

fn parse_version(value: &str) -> Option<Vec<u64>> {
    let trimmed = value.trim().trim_start_matches(['v', 'V']);
    let mut parts = Vec::new();

    for component in trimmed.split('.') {
        // A vendor suffix (1.2.3-beta) is not part of the numeric order.
        let digits = component
            .trim()
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .collect::<String>();

        if digits.is_empty() {
            return None;
        }

        parts.push(digits.parse().ok()?);
    }

    (!parts.is_empty()).then_some(parts)
}

/// Compare dotted versions. None means one side is not numeric, which the
/// caller must treat as Unknown rather than a failed comparison.
pub fn version_at_least(actual: &str, required: &str) -> Option<bool> {
    let actual = parse_version(actual)?;
    let required = parse_version(required)?;
    let length = actual.len().max(required.len());

    for index in 0..length {
        let left = actual.get(index).copied().unwrap_or(0);
        let right = required.get(index).copied().unwrap_or(0);

        if left != right {
            return Some(left > right);
        }
    }

    Some(true)
}

fn unknown_rule(
    description: String,
    detail: impl Into<String>,
) -> (DetectionResult, DetectionState) {
    (
        DetectionResult {
            rule: description,
            detected: false,
            detail: Some(detail.into()),
        },
        DetectionState::Unknown,
    )
}

fn evaluate_rule(
    rule: &DetectionRule,
    probe: &dyn Probe,
    version: &mut Option<String>,
) -> (DetectionResult, DetectionState) {
    let description = rule.description();
    let required = rule_required(rule);
    let expand = |value: &str| expand_env_vars(value, |name| std::env::var(name).ok());

    let (presence, observed, detail) = match rule.kind.as_str() {
        "file" => {
            let path = rule.path.as_deref().unwrap_or("").trim();

            if path.is_empty() {
                return unknown_rule(description, "The rule has no path.");
            }

            let path = match expand(path) {
                Ok(path) => path,
                Err(error) => return unknown_rule(description, error),
            };

            let exists = probe.file_exists(&path);

            if !exists {
                (DetectionState::Absent, None, None)
            } else {
                let file_version = probe.file_version(&path);

                if let Some(found) = file_version.as_ref() {
                    if version.is_none() {
                        *version = Some(found.clone());
                    }
                }

                match rule.version.as_deref().filter(|value| !value.is_empty()) {
                    Some(required_version) => match file_version.as_deref() {
                        Some(found) => match version_at_least(found, required_version) {
                            Some(true) => (DetectionState::Present, file_version, None),
                            Some(false) => (DetectionState::Absent, file_version, None),
                            None => {
                                return unknown_rule(
                                    description,
                                    format!(
                                        "The file reports version '{found}', which cannot be compared with '{required_version}'."
                                    ),
                                );
                            }
                        },
                        None => {
                            return unknown_rule(
                                description,
                                "The file exists but reports no version, so the version rule cannot be evaluated.",
                            );
                        }
                    },
                    None => (DetectionState::Present, file_version, None),
                }
            }
        }
        "registry" => {
            let key = rule.key.as_deref().unwrap_or("").trim();

            if key.is_empty() {
                return unknown_rule(description, "The rule has no registry key.");
            }

            let key = match expand(key) {
                Ok(key) => key,
                Err(error) => return unknown_rule(description, error),
            };

            let value_name = rule.value_name.as_deref().filter(|name| !name.is_empty());
            let value = probe.registry_value(&key, value_name);

            match value.as_deref() {
                Some(data) => {
                    match rule
                        .equals
                        .as_deref()
                        .filter(|expected| !expected.is_empty())
                    {
                        Some(expected) => {
                            let expected = match expand(expected) {
                                Ok(expected) => expected,
                                Err(error) => return unknown_rule(description, error),
                            };

                            if data == expected {
                                (DetectionState::Present, value, None)
                            } else {
                                (DetectionState::Absent, value, None)
                            }
                        }
                        None => (DetectionState::Present, value, None),
                    }
                }
                None => (DetectionState::Absent, None, None),
            }
        }
        "msi" => {
            let product_code = rule.product_code.as_deref().unwrap_or("").trim();
            let trimmed =
                product_code.trim_matches(|character| character == '{' || character == '}');

            if !is_guid(trimmed) {
                return unknown_rule(description, "The MSI rule has no valid ProductCode GUID.");
            }

            let installed = probe.msi_product_installed(trimmed);

            (
                if installed {
                    DetectionState::Present
                } else {
                    DetectionState::Absent
                },
                None,
                None,
            )
        }
        other => {
            return unknown_rule(
                description,
                format!("Unsupported detection rule type '{other}'."),
            );
        }
    };

    if presence == DetectionState::Unknown {
        return unknown_rule(description, detail.unwrap_or_else(|| "unknown".into()));
    }

    let satisfied = (presence == DetectionState::Present) == required;
    let state = if satisfied {
        DetectionState::Present
    } else {
        DetectionState::Absent
    };

    (
        DetectionResult {
            rule: description,
            detected: satisfied,
            detail: detail.or(observed.filter(|_| required)),
        },
        state,
    )
}

fn is_guid(value: &str) -> bool {
    let bytes = value.as_bytes();

    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// Evaluate every rule. Detection is an AND across rules, matching Intune.
/// Any Unknown rule makes the whole evaluation Unknown, so callers never
/// mistake "could not check" for "absent".
pub fn evaluate_detection(rules: &[DetectionRule], probe: &dyn Probe) -> DetectionEvaluation {
    let mut results = Vec::with_capacity(rules.len());
    let mut version = None;
    let mut unknown = rules.is_empty();
    let mut all_satisfied = !rules.is_empty();

    for rule in rules {
        let (result, state) = evaluate_rule(rule, probe, &mut version);

        if state == DetectionState::Unknown {
            unknown = true;
            all_satisfied = false;
        } else if state == DetectionState::Absent {
            all_satisfied = false;
        }

        results.push(result);
    }

    let state = if unknown {
        DetectionState::Unknown
    } else if all_satisfied {
        DetectionState::Present
    } else {
        DetectionState::Absent
    };

    DetectionEvaluation {
        state,
        detected: state == DetectionState::Present,
        version,
        results,
    }
}

/// One Win32 command as delivered by the server.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Win32Command {
    pub command_id: String,
    pub kind: String,
    pub application_id: String,
    #[serde(default)]
    pub installer_id: Option<String>,
    pub name: String,
    pub bundle_id: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
    pub command: String,
    #[serde(default)]
    pub working_directory: Option<String>,
    #[serde(default)]
    pub success_exit_codes: Vec<i32>,
    #[serde(default)]
    pub reboot_exit_codes: Vec<i32>,
    #[serde(default)]
    pub detection_rules: Vec<DetectionRule>,
    #[serde(default = "system_context")]
    pub context: String,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
}

fn system_context() -> String {
    "system".into()
}

fn default_timeout_seconds() -> u64 {
    3600
}

impl Win32Command {
    fn is_install(&self) -> bool {
        self.kind == "install"
    }

    fn success_codes(&self) -> Vec<i32> {
        if self.success_exit_codes.is_empty() {
            vec![0]
        } else {
            self.success_exit_codes.clone()
        }
    }

    fn reboot_codes(&self) -> Vec<i32> {
        if self.reboot_exit_codes.is_empty() {
            vec![REBOOT_REQUIRED_EXIT_CODE]
        } else {
            self.reboot_exit_codes.clone()
        }
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_seconds.clamp(1, MAX_TIMEOUT_SECONDS))
    }
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionResult {
    pub command_id: String,
    pub application_id: String,
    pub kind: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reboot_required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    pub detection: Vec<DetectionResult>,
    pub stdout: String,
    pub stderr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

impl ExecutionResult {
    fn unsupported(command: &Win32Command, detail: String) -> Self {
        Self {
            command_id: command.command_id.clone(),
            application_id: command.application_id.clone(),
            kind: command.kind.clone(),
            outcome: "unsupported".into(),
            exit_code: None,
            version: None,
            reboot_required: None,
            retryable: None,
            detection: Vec::new(),
            stdout: String::new(),
            stderr: String::new(),
            detail: Some(detail),
            duration_ms: None,
        }
    }

    fn failed(command: &Win32Command, detail: String, retryable: bool) -> Self {
        Self {
            command_id: command.command_id.clone(),
            application_id: command.application_id.clone(),
            kind: command.kind.clone(),
            outcome: "failed".into(),
            exit_code: None,
            version: None,
            reboot_required: None,
            retryable: retryable.then_some(true),
            detection: Vec::new(),
            stdout: String::new(),
            stderr: String::new(),
            detail: Some(detail),
            duration_ms: None,
        }
    }
}

/// Whether a URL is safe to fetch: HTTPS only, no whitespace or control bytes.
pub fn is_https_url(value: &str) -> bool {
    let trimmed = value.trim();

    trimmed.starts_with("https://")
        && trimmed.len() > "https://".len()
        && !trimmed
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|character| character.is_ascii_hexdigit())
}

/// A path-safe directory name derived from an application id.
pub fn temp_directory_name(application_id: &str) -> String {
    let sanitised = application_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();

    if sanitised.is_empty() {
        "app".into()
    } else {
        sanitised
    }
}

/// A path-safe file name that keeps its extension. The server supplies a
/// display name, not a path, so any directory component is dropped.
pub fn temp_file_name(file_name: &str) -> String {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or("").trim();

    let sanitised = base
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric()
                || character == '-'
                || character == '_'
                || character == '.'
            {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();

    if sanitised.is_empty() || sanitised == "." || sanitised == ".." {
        "package".into()
    } else {
        sanitised
    }
}

/// Resolve the command's working directory inside the package temp directory.
/// A relative path that escapes it is rejected rather than run against an
/// arbitrary location.
pub fn working_directory(root: &Path, requested: Option<&str>) -> Option<PathBuf> {
    let Some(requested) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return Some(root.to_path_buf());
    };

    let text = requested;

    // Path parsing follows the host, but a queued command may have been authored
    // on Windows. Reject both separator styles and drive/UNC prefixes on every
    // platform, then join the parts so a Windows path is still correct.
    if text.starts_with('/')
        || text.starts_with('\\')
        || (text.len() >= 2 && text.as_bytes()[1] == b':')
    {
        return None;
    }

    let parts = text
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();

    if parts.contains(&"..") {
        return None;
    }

    let mut path = root.to_path_buf();

    for part in parts {
        path.push(part);
    }

    Some(path)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];

    loop {
        let read = file.read(&mut buffer)?;

        if read == 0 {
            break;
        }

        hasher.update(&buffer[..read]);
    }

    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Download a package. The implementation must write to destination.
pub trait PackageFetcher {
    fn fetch(&self, url: &str, destination: &Path) -> Result<(), String>;
}

/// Run a command line in a directory with a timeout.
pub trait CommandRunner {
    fn run(&self, command: &str, directory: &Path, timeout: Duration) -> CommandOutput;
}

/// Download, verify, run and evaluate one command.
///
/// The sequence is the security boundary: an HTTPS URL is required, the bytes
/// are hashed before they are executed, and the temp directory is removed even
/// when the command fails. The temp directory is created under temp_root so the
/// caller controls where package bytes may land.
pub fn execute(
    command: &Win32Command,
    temp_root: &Path,
    probe: &dyn Probe,
    fetcher: &dyn PackageFetcher,
    runner: &dyn CommandRunner,
) -> ExecutionResult {
    let started = Instant::now();

    if command.context != "system" {
        return ExecutionResult::failed(
            command,
            "Per-user Win32 installs are not supported; the agent only runs commands as SYSTEM."
                .into(),
            false,
        );
    }

    if command.command.trim().is_empty() {
        return ExecutionResult::failed(command, "The queued command line is empty.".into(), false);
    }

    if command.detection_rules.is_empty() {
        return ExecutionResult::failed(
            command,
            "The queued command has no detection rules, so its result cannot be verified.".into(),
            false,
        );
    }

    let root = temp_root.join(temp_directory_name(&command.application_id));

    if let Err(error) = fs::create_dir(&root) {
        return ExecutionResult::failed(
            command,
            format!(
                "Could not create the package temp directory at {} (it must not already exist): {error}",
                root.display()
            ),
            false,
        );
    }

    let directory = match working_directory(&root, command.working_directory.as_deref()) {
        Some(directory) => directory,
        None => {
            let _ = fs::remove_dir_all(&root);

            return ExecutionResult::failed(
                command,
                "The working directory must be relative and stay inside the package directory."
                    .into(),
                false,
            );
        }
    };

    let result = execute_in(command, &root, &directory, probe, fetcher, runner, started);

    let _ = fs::remove_dir_all(&root);

    result
}

fn already_satisfied(
    command: &Win32Command,
    outcome: &str,
    evaluation: DetectionEvaluation,
    detail: &str,
    started: Instant,
) -> ExecutionResult {
    ExecutionResult {
        command_id: command.command_id.clone(),
        application_id: command.application_id.clone(),
        kind: command.kind.clone(),
        outcome: outcome.into(),
        exit_code: None,
        version: evaluation.version.or_else(|| command.version.clone()),
        reboot_required: None,
        retryable: None,
        detection: evaluation.results,
        stdout: String::new(),
        stderr: String::new(),
        detail: Some(detail.into()),
        duration_ms: Some(started.elapsed().as_millis() as i64),
    }
}

fn execute_in(
    command: &Win32Command,
    root: &Path,
    directory: &Path,
    probe: &dyn Probe,
    fetcher: &dyn PackageFetcher,
    runner: &dyn CommandRunner,
    started: Instant,
) -> ExecutionResult {
    // Idempotency: a check-in repeats the same command, so satisfy it from the
    // detection rules before downloading or running anything. Unknown is not
    // absent: an uninstall it cannot verify must not delete provenance.
    let before = evaluate_detection(&command.detection_rules, probe);

    if command.is_install() && before.state == DetectionState::Present {
        return already_satisfied(
            command,
            "installed",
            before,
            "The detection rules already report the app as installed; the installer was not run.",
            started,
        );
    }

    if !command.is_install() && before.state == DetectionState::Absent {
        return already_satisfied(
            command,
            "removed",
            before,
            "The detection rules already report the app as absent; the uninstall command was not run.",
            started,
        );
    }

    if !command.is_install() && before.state == DetectionState::Unknown {
        return already_satisfied(
            command,
            "unsupported",
            before,
            "The detection rules cannot be evaluated, so the uninstall was not attempted.",
            started,
        );
    }

    if command.is_install() {
        let Some(url) = command.url.as_deref().map(str::trim) else {
            return ExecutionResult::failed(
                command,
                "The command has no package URL.".into(),
                false,
            );
        };

        if !is_https_url(url) {
            return ExecutionResult::failed(
                command,
                "The package URL must be an absolute HTTPS URL.".into(),
                false,
            );
        }

        let Some(expected) = command
            .sha256
            .as_deref()
            .filter(|value| is_sha256_hex(value))
        else {
            return ExecutionResult::failed(
                command,
                "The package needs a 64-character SHA-256 before it can be executed.".into(),
                false,
            );
        };

        let file_name = command
            .file_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(temp_file_name)
            .unwrap_or_else(|| "package".into());
        let destination = root.join(file_name);

        if let Err(error) = fetcher.fetch(url, &destination) {
            return ExecutionResult::failed(
                command,
                format!("The package could not be downloaded: {error}"),
                false,
            );
        }

        let actual = match sha256_file(&destination) {
            Ok(actual) => actual,
            Err(error) => {
                return ExecutionResult::failed(
                    command,
                    format!("The downloaded package could not be hashed: {error}"),
                    false,
                );
            }
        };

        if !actual.eq_ignore_ascii_case(expected) {
            return ExecutionResult::failed(
                command,
                format!(
                    "The package hash does not match the queued SHA-256 (expected {expected}, got {actual}). Nothing was executed."
                ),
                false,
            );
        }
    }

    let output = runner.run(&command.command, directory, command.timeout());
    let class = match output.exit_code {
        Some(code) => classify_exit_code(code, &command.success_codes(), &command.reboot_codes()),
        None => ExitClass::Failure,
    };

    let evaluation = if output.error.is_none() && !output.timed_out {
        evaluate_detection(&command.detection_rules, probe)
    } else {
        DetectionEvaluation {
            state: DetectionState::Unknown,
            detected: false,
            version: None,
            results: Vec::new(),
        }
    };

    let (stdout, _) = crate::exec::capped(&output.stdout);
    let (stderr, _) = crate::exec::capped(&output.stderr);

    let (outcome, retryable, reboot_required) = match class {
        ExitClass::RetryableFailure => ("failed", Some(true), None),
        ExitClass::Failure => ("failed", None, None),
        ExitClass::Success | ExitClass::RebootRequired => {
            let reboot = (class == ExitClass::RebootRequired).then_some(true);

            let installed = if command.is_install() {
                evaluation.state == DetectionState::Present
            } else {
                evaluation.state == DetectionState::Absent
            };

            if installed {
                (
                    if command.is_install() {
                        "installed"
                    } else {
                        "removed"
                    },
                    None,
                    reboot,
                )
            } else if class == ExitClass::RebootRequired {
                // 3010 says the install needs a reboot before it can be
                // observed, including when detection is currently unreadable.
                // Keep the command deferred instead of failing it.
                ("pending-reboot", None, reboot)
            } else if evaluation.state == DetectionState::Unknown {
                // A command that ran but could not be verified is Unsupported,
                // not a success or a hard "not detected".
                ("unsupported", None, reboot)
            } else {
                ("not-detected", None, reboot)
            }
        }
    };

    let unknown_detail = evaluation
        .results
        .iter()
        .find(|result| !result.detected && result.detail.is_some())
        .and_then(|result| result.detail.clone());

    let detail = if let Some(error) = output.error.as_deref() {
        Some(error.to_owned())
    } else if output.timed_out {
        Some("The command exceeded its timeout and was stopped.".into())
    } else if outcome == "unsupported" {
        Some(unknown_detail.unwrap_or_else(|| {
            "The detection rules could not be evaluated, so the result is unknown.".into()
        }))
    } else if outcome == "pending-reboot" {
        Some(
            "The installer requested a reboot; the command is deferred so detection can be checked after it."
                .into(),
        )
    } else if outcome == "not-detected" {
        Some(if command.is_install() {
            "The command exited successfully but the detection rules still report the app as absent."
                .into()
        } else {
            "The uninstall command exited successfully but the detection rules still report the app as present."
                .into()
        })
    } else if retryable == Some(true) {
        Some("Another installation is in progress (1618); the agent will retry.".into())
    } else {
        None
    };

    ExecutionResult {
        command_id: command.command_id.clone(),
        application_id: command.application_id.clone(),
        kind: command.kind.clone(),
        outcome: outcome.into(),
        exit_code: output.exit_code,
        version: evaluation.version.or_else(|| command.version.clone()),
        reboot_required,
        retryable,
        detection: evaluation.results,
        stdout,
        stderr,
        detail,
        duration_ms: Some(started.elapsed().as_millis() as i64),
    }
}

/// Shared no-op probe for non-Windows hosts.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullProbe;

impl Probe for NullProbe {
    fn file_exists(&self, _path: &str) -> bool {
        false
    }

    fn file_version(&self, _path: &str) -> Option<String> {
        None
    }

    fn registry_value(&self, _key: &str, _value_name: Option<&str>) -> Option<String> {
        None
    }

    fn msi_product_installed(&self, _product_code: &str) -> bool {
        false
    }
}

/// Parse the data column of one reg.exe result line.
///
/// reg.exe separates the name and type with runs of spaces (Wine uses four
/// spaces, Windows usually a tab). Splitting on tabs therefore finds no data
/// column and every value-name rule silently reports absent. Find the REG_*
/// type token instead and take everything after it, preserving the value
/// text's own spacing.
pub fn parse_reg_query(output: &str) -> Option<String> {
    for line in output.lines() {
        let line = line.trim_end();

        // Value lines are indented; the key line is not. Skipping the key line
        // also avoids matching a key whose name contains "REG_".
        if !line.chars().next().is_some_and(char::is_whitespace) {
            continue;
        }

        let Some(position) = line.find("REG_") else {
            continue;
        };

        // The type must start a token, not appear inside a value name.
        if position > 0
            && !line[..position]
                .chars()
                .last()
                .is_some_and(char::is_whitespace)
        {
            continue;
        }

        let rest = &line[position..];

        let Some(type_end) = rest.find(char::is_whitespace) else {
            return Some(String::new());
        };

        return Some(rest[type_end..].trim().to_owned());
    }

    None
}

/// Wait for a reader thread's payload but never block the daemon forever.
/// A grandchild can keep a pipe open after the tree was killed; the caller
/// abandons the reader instead of wedging the whole application channel.
pub fn receive_with_deadline<T>(
    receiver: std::sync::mpsc::Receiver<T>,
    deadline: Duration,
) -> Option<T> {
    receiver.recv_timeout(deadline).ok()
}

pub fn is_agent_env_name(name: &str) -> bool {
    name.to_ascii_uppercase().starts_with("MATTRAX_")
}

/// Remove the agent's own environment from a child so the device token cannot
/// be reflected into captured installer output or inherited by a spawned shell.
pub fn scrub_agent_environment(command: &mut std::process::Command) {
    for (key, _) in std::env::vars_os() {
        if is_agent_env_name(&key.to_string_lossy()) {
            command.env_remove(key);
        }
    }
}

pub const MAX_PACKAGE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::thread;

    pub struct SystemProbe;

    fn reg_query(arguments: &[&str]) -> Option<String> {
        let output = Command::new("reg.exe").args(arguments).output().ok()?;

        if !output.status.success() {
            return None;
        }

        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Try the 64-bit view first, then the 32-bit view. A rule written for a
    /// 32-bit installer otherwise reports absent on a 64-bit device.
    fn reg_query_views(arguments: &[&str]) -> Option<String> {
        let mut sixty_four = arguments.to_vec();
        sixty_four.push("/reg:64");

        if let Some(output) = reg_query(&sixty_four) {
            return Some(output);
        }

        let mut thirty_two = arguments.to_vec();
        thirty_two.push("/reg:32");

        reg_query(&thirty_two)
    }

    impl Probe for SystemProbe {
        fn file_exists(&self, path: &str) -> bool {
            Path::new(path).exists()
        }

        fn file_version(&self, path: &str) -> Option<String> {
            // FileVersionInfo has no stable command-line surface, so PowerShell
            // reads it. FileVersion is the product's display version; fall back
            // to ProductVersion for installers that only populate one.
            let mut command = Command::new("powershell.exe");
            scrub_agent_environment(&mut command);

            let output = command
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$item = Get-Item -LiteralPath $env:MATTRAX_DETECT_PATH -ErrorAction Stop; $v = $item.VersionInfo.FileVersion; if ([string]::IsNullOrWhiteSpace($v)) { $v = $item.VersionInfo.ProductVersion }; $v",
                ])
                .env("MATTRAX_DETECT_PATH", path)
                .output()
                .ok()?;

            if !output.status.success() {
                return None;
            }

            let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();

            (!value.is_empty()).then_some(value)
        }

        fn registry_value(&self, key: &str, value_name: Option<&str>) -> Option<String> {
            match value_name {
                None => reg_query_views(&["query", key]).map(|_| String::new()),
                Some(name) => {
                    let output = reg_query_views(&["query", key, "/v", name])?;

                    parse_reg_query(&output)
                }
            }
        }

        fn msi_product_installed(&self, product_code: &str) -> bool {
            let trimmed = product_code
                .trim()
                .trim_matches(|character| character == '{' || character == '}')
                .to_uppercase();

            if !is_guid(trimmed.as_str()) {
                return false;
            }

            let code = format!("{{{trimmed}}}");

            [
                format!(
                    "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{code}"
                ),
                format!(
                    "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{code}"
                ),
                format!("HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{code}"),
            ]
            .iter()
            .any(|key| reg_query_views(&["query", key]).is_some())
        }
    }

    pub struct CurlFetcher;

    impl PackageFetcher for CurlFetcher {
        fn fetch(&self, url: &str, destination: &Path) -> Result<(), String> {
            let max_filesize = MAX_PACKAGE_BYTES.to_string();
            let output = Command::new("curl.exe")
                .args([
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--location",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--connect-timeout",
                    "30",
                    "--max-time",
                    "3600",
                    "--max-filesize",
                    &max_filesize,
                    "--output",
                ])
                .arg(destination)
                .arg(url.trim())
                .output()
                .map_err(|error| format!("could not start curl: {error}"))?;

            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr)
                    .trim()
                    .chars()
                    .take(500)
                    .collect());
            }

            let size = fs::metadata(destination)
                .map_err(|error| format!("could not stat the downloaded package: {error}"))?
                .len();

            if size > MAX_PACKAGE_BYTES {
                return Err(format!(
                    "The downloaded package is {size} bytes, above the {MAX_PACKAGE_BYTES}-byte limit."
                ));
            }

            Ok(())
        }
    }

    pub struct SystemRunner;

    impl CommandRunner for SystemRunner {
        fn run(&self, command_line: &str, directory: &Path, timeout: Duration) -> CommandOutput {
            let mut command = Command::new("cmd.exe");
            scrub_agent_environment(&mut command);

            // raw_arg appends the command line verbatim. Passing it through the
            // normal argument encoder applies MSVCRT quoting and turns
            // "C:\Program Files\...\setup.exe" /S into broken quoting.
            // cmd /S /C strips the first and last quote on the line. Wrap the
            // whole command in the canonical extra pair so a quoted executable
            // path plus quoted arguments survives intact.
            command
                .args(["/D", "/S", "/C"])
                .raw_arg(format!("\"{command_line}\""))
                .current_dir(directory)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    return CommandOutput {
                        exit_code: None,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                        timed_out: false,
                        error: Some(format!("could not start cmd.exe: {error}")),
                    };
                }
            };

            let (stdout_sender, stdout_receiver) = mpsc::channel();
            let (stderr_sender, stderr_receiver) = mpsc::channel();

            if let Some(mut pipe) = child.stdout.take() {
                thread::spawn(move || {
                    let data = crate::util::read_capped(&mut pipe, crate::OUTPUT_LIMIT)
                        .map(|(data, _)| data)
                        .unwrap_or_default();
                    let _ = stdout_sender.send(data);
                });
            }

            if let Some(mut pipe) = child.stderr.take() {
                thread::spawn(move || {
                    let data = crate::util::read_capped(&mut pipe, crate::OUTPUT_LIMIT)
                        .map(|(data, _)| data)
                        .unwrap_or_default();
                    let _ = stderr_sender.send(data);
                });
            }

            let timed_out = wait_with_timeout(&mut child, timeout);
            let status = child.wait().ok();

            CommandOutput {
                exit_code: status.and_then(|status| status.code()),
                stdout: receive_with_deadline(stdout_receiver, Duration::from_secs(2))
                    .unwrap_or_default(),
                stderr: receive_with_deadline(stderr_receiver, Duration::from_secs(2))
                    .unwrap_or_default(),
                timed_out,
                error: None,
            }
        }
    }

    fn kill_tree(child: &mut Child) {
        let pid = child.id().to_string();

        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid])
            .output();
        let _ = child.kill();
    }

    fn wait_with_timeout(child: &mut Child, timeout: Duration) -> bool {
        let started = Instant::now();
        let mut terminated_at: Option<Instant> = None;

        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return terminated_at.is_some(),
                Ok(None) => {}
            }

            if terminated_at.is_none() && started.elapsed() >= timeout {
                // cmd.exe may have spawned an installer. Killing only cmd
                // leaves the grandchild running (and holding the pipes), so
                // kill the whole tree and then close our side.
                kill_tree(child);
                terminated_at = Some(Instant::now());
            } else if terminated_at.is_some_and(|at| at.elapsed() >= TERMINATE_GRACE) {
                kill_tree(child);
                return true;
            }

            thread::sleep(Duration::from_millis(50));
        }
    }

    fn icacls(path: &Path, extra: &[&str]) -> Result<(), String> {
        let output = Command::new("icacls")
            .arg(path)
            .args(extra)
            .output()
            .map_err(|error| format!("could not restrict {}: {error}", path.display()))?;

        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr)
                .trim()
                .chars()
                .take(500)
                .collect())
        }
    }

    fn ensure_system_directory(path: &Path, allow_existing: bool) -> Result<(), String> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                use std::os::windows::fs::MetadataExt;

                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

                if !allow_existing {
                    return Err(format!(
                        "The package temp directory {} already exists; refusing to reuse it.",
                        path.display()
                    ));
                }

                if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    || metadata.file_type().is_symlink()
                {
                    return Err(format!(
                        "{} is a reparse point; refusing to use it for package downloads.",
                        path.display()
                    ));
                }

                if !metadata.is_dir() {
                    return Err(format!("{} is not a directory.", path.display()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(path)
                    .map_err(|error| format!("could not create {}: {error}", path.display()))?;
            }
            Err(error) => {
                return Err(format!("could not inspect {}: {error}", path.display()));
            }
        }

        // Take ownership and replace the inherited ACE with SYSTEM-only. The
        // parent levels may have been created by a previous run (or a standard
        // user); both are reset before the nonce directory is created.
        icacls(path, &["/setowner", "*S-1-5-18"])?;
        icacls(path, &["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F"])
    }

    /// Create the unique per-run base directory, refusing a pre-existing path,
    /// and restrict it and its Mattrax parent levels to SYSTEM. A predictable
    /// directory under ProgramData that inherits the Users-create-subfolders
    /// ACE lets a local user replace or junction it between runs.
    pub fn prepare_temp_root(root: &Path) -> Result<(), String> {
        let win32 = root
            .parent()
            .ok_or_else(|| "The package temp directory has no parent.".to_owned())?;
        let mattrax = win32
            .parent()
            .ok_or_else(|| "The package root has no parent.".to_owned())?;

        ensure_system_directory(mattrax, true)?;
        ensure_system_directory(win32, true)?;
        ensure_system_directory(root, false)
    }

    pub fn agent_temp_root() -> PathBuf {
        let base = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));

        base.join("Mattrax")
            .join("win32")
            .join(crate::util::random_hex(16))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub struct SystemProbe;

    impl Probe for SystemProbe {
        fn file_exists(&self, _path: &str) -> bool {
            false
        }

        fn file_version(&self, _path: &str) -> Option<String> {
            None
        }

        fn registry_value(&self, _key: &str, _value_name: Option<&str>) -> Option<String> {
            None
        }

        fn msi_product_installed(&self, _product_code: &str) -> bool {
            false
        }
    }

    pub struct CurlFetcher;

    impl PackageFetcher for CurlFetcher {
        fn fetch(&self, _url: &str, _destination: &Path) -> Result<(), String> {
            Err("Windows package downloads are only supported on Windows.".into())
        }
    }

    pub struct SystemRunner;

    impl CommandRunner for SystemRunner {
        fn run(&self, _command: &str, _directory: &Path, _timeout: Duration) -> CommandOutput {
            CommandOutput {
                exit_code: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                timed_out: false,
                error: Some("Windows commands are only supported on Windows.".into()),
            }
        }
    }

    pub fn prepare_temp_root(root: &Path) -> Result<(), String> {
        fs::create_dir_all(root)
            .map_err(|error| format!("could not create the package root: {error}"))
    }

    pub fn agent_temp_root() -> PathBuf {
        std::env::temp_dir()
            .join("mattrax-win32")
            .join(crate::util::random_hex(16))
    }
}

pub use platform::{CurlFetcher, SystemProbe, SystemRunner};

/// Execute one command with the live platform implementations.
///
/// Off Windows this returns an unsupported failure so a development host and
/// the server contract stay honest about what happened.
pub fn run_live(command: &Win32Command) -> ExecutionResult {
    if cfg!(not(windows)) {
        return ExecutionResult::unsupported(
            command,
            "Win32 execution is only supported on Windows.".into(),
        );
    }

    let temp_root = platform::agent_temp_root();

    if let Err(error) = platform::prepare_temp_root(&temp_root) {
        return ExecutionResult::failed(
            command,
            format!("Could not prepare the package directory: {error}"),
            false,
        );
    }

    let result = execute(
        command,
        &temp_root,
        &SystemProbe,
        &CurlFetcher,
        &SystemRunner,
    );

    let _ = fs::remove_dir_all(&temp_root);

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeProbe {
        files: HashMap<String, Option<String>>,
        registry: HashMap<(String, Option<String>), Option<String>>,
        msi: Vec<String>,
    }

    impl Probe for FakeProbe {
        fn file_exists(&self, path: &str) -> bool {
            self.files.contains_key(path)
        }

        fn file_version(&self, path: &str) -> Option<String> {
            self.files.get(path).cloned().flatten()
        }

        fn registry_value(&self, key: &str, value_name: Option<&str>) -> Option<String> {
            self.registry
                .get(&(key.to_owned(), value_name.map(str::to_owned)))
                .cloned()
                .flatten()
        }

        fn msi_product_installed(&self, product_code: &str) -> bool {
            self.msi.iter().any(|code| code == product_code)
        }
    }

    /// File-system probe used when a test needs detection to change once the
    /// fetcher writes the package.
    struct FsProbe;

    impl Probe for FsProbe {
        fn file_exists(&self, path: &str) -> bool {
            Path::new(path).exists()
        }

        fn file_version(&self, _path: &str) -> Option<String> {
            None
        }

        fn registry_value(&self, _key: &str, _value_name: Option<&str>) -> Option<String> {
            None
        }

        fn msi_product_installed(&self, _product_code: &str) -> bool {
            false
        }
    }

    fn file_rule(path: &str, version: Option<&str>) -> DetectionRule {
        DetectionRule {
            kind: "file".into(),
            path: Some(path.into()),
            key: None,
            value_name: None,
            product_code: None,
            exists: None,
            equals: None,
            version: version.map(str::to_owned),
        }
    }

    fn registry_rule(key: &str, value: &str, equals: Option<&str>) -> DetectionRule {
        DetectionRule {
            kind: "registry".into(),
            path: None,
            key: Some(key.into()),
            value_name: Some(value.into()),
            product_code: None,
            exists: None,
            equals: equals.map(str::to_owned),
            version: None,
        }
    }

    fn command(kind: &str) -> Win32Command {
        Win32Command {
            command_id: "cmd-1".into(),
            kind: kind.into(),
            application_id: "app/one".into(),
            installer_id: Some("installer-1".into()),
            name: "Vendor Tool".into(),
            bundle_id: "Vendor.Tool".into(),
            version: Some("3.0".into()),
            url: Some("https://cdn.example.test/tool.exe".into()),
            sha256: Some("ab".repeat(32)),
            file_name: Some("tool.exe".into()),
            command: "tool.exe /S".into(),
            working_directory: None,
            success_exit_codes: vec![0],
            reboot_exit_codes: vec![3010],
            detection_rules: vec![file_rule(r"C:\Program Files\Vendor\tool.exe", None)],
            context: "system".into(),
            timeout_seconds: 60,
        }
    }

    #[derive(Default)]
    struct FakeFetcher {
        bytes: Vec<u8>,
        calls: RefCell<Vec<(String, PathBuf)>>,
    }

    impl PackageFetcher for FakeFetcher {
        fn fetch(&self, url: &str, destination: &Path) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push((url.into(), destination.to_path_buf()));
            fs::write(destination, &self.bytes).map_err(|error| error.to_string())
        }
    }

    #[derive(Default)]
    struct FakeRunner {
        exit_code: Option<i32>,
        calls: RefCell<Vec<String>>,
        timeout: RefCell<bool>,
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, command: &str, _directory: &Path, _timeout: Duration) -> CommandOutput {
            self.calls.borrow_mut().push(command.into());

            CommandOutput {
                exit_code: self.exit_code,
                stdout: b"installed".to_vec(),
                stderr: Vec::new(),
                timed_out: *self.timeout.borrow(),
                error: None,
            }
        }
    }

    #[test]
    fn classifies_installer_exit_codes() {
        assert_eq!(classify_exit_code(0, &[0], &[3010]), ExitClass::Success);
        assert_eq!(
            classify_exit_code(3010, &[0], &[3010]),
            ExitClass::RebootRequired
        );
        assert_eq!(
            classify_exit_code(3010, &[0, 3010], &[3010]),
            ExitClass::RebootRequired
        );
        assert_eq!(
            classify_exit_code(1618, &[0], &[3010]),
            ExitClass::RetryableFailure
        );
        assert_eq!(classify_exit_code(1, &[0], &[3010]), ExitClass::Failure);
        assert_eq!(
            classify_exit_code(1641, &[0, 1641], &[3010]),
            ExitClass::Success
        );
    }

    #[test]
    fn compares_dotted_versions_numerically() {
        assert_eq!(version_at_least("1.2.10", "1.2.9"), Some(true));
        assert_eq!(version_at_least("1.2", "1.2.0"), Some(true));
        assert_eq!(version_at_least("2.0.0.0", "1.9.9"), Some(true));
        assert_eq!(version_at_least("v1.2.3", "1.2.3"), Some(true));
        assert_eq!(version_at_least("1.2.9", "1.2.10"), Some(false));
        assert_eq!(version_at_least("1.2.3-beta", "1.2.3"), Some(true));
        assert_eq!(version_at_least("", "1.0"), None);
        assert_eq!(version_at_least("not-a-version", "1.0"), None);
    }

    #[test]
    fn identifies_agent_environment_variables() {
        assert!(is_agent_env_name("MATTRAX_DEVICE_TOKEN"));
        assert!(is_agent_env_name("mattrax_server_url"));
        assert!(!is_agent_env_name("PATH"));
        assert!(!is_agent_env_name("ProgramFiles"));
    }

    #[test]
    fn expands_windows_environment_variables() {
        let lookup = |name: &str| match name {
            "ProgramFiles" => Some(r"C:\Program Files".into()),
            "ProgramData" => Some(r"C:\ProgramData".into()),
            _ => None,
        };

        assert_eq!(
            expand_env_vars(r"%ProgramFiles%\Vendor\tool.exe", lookup).unwrap(),
            r"C:\Program Files\Vendor\tool.exe"
        );
        assert_eq!(
            expand_env_vars(r"%ProgramData%\Vendor", lookup).unwrap(),
            r"C:\ProgramData\Vendor"
        );
        assert!(expand_env_vars(r"%Missing%\tool.exe", lookup).is_err());
        assert_eq!(expand_env_vars("plain", lookup).unwrap(), "plain");
    }

    #[test]
    fn parses_reg_query_output_with_tabs_and_wine_spaces() {
        // Windows reg.exe pads with tabs (and sometimes spaces around them).
        assert_eq!(
            parse_reg_query(
                "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor\r\n    Version    REG_SZ    3.2.1\r\n\r\n"
            )
            .as_deref(),
            Some("3.2.1")
        );

        // Wine (and some locale builds) uses four spaces instead of a tab.
        assert_eq!(
            parse_reg_query(
                "HKEY_CURRENT_USER\\Software\\Vendor\n    Version    REG_SZ    3.2.1\n"
            )
            .as_deref(),
            Some("3.2.1")
        );

        assert_eq!(
            parse_reg_query(
                "HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor\n    Enabled    REG_DWORD    0x1\n"
            )
            .as_deref(),
            Some("0x1")
        );

        // A REG_EXPAND_SZ value keeps its internal spacing.
        assert_eq!(
            parse_reg_query(
                "HKEY_LOCAL_MACHINE\\SOFTWARE\\Vendor\n    Path    REG_EXPAND_SZ    C:\\Program Files\\Vendor  App\n"
            )
            .as_deref(),
            Some(r"C:\Program Files\Vendor  App")
        );

        assert_eq!(
            parse_reg_query("KEY\n    Name    REG_SZ\n").as_deref(),
            Some("")
        );
        assert_eq!(parse_reg_query("KEY\n    nothing here\n"), None);
    }

    #[test]
    fn a_reader_that_never_finishes_is_abandoned() {
        let (sender, receiver) = std::sync::mpsc::channel();

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let _ = sender.send(vec![b'x']);
        });

        let started = Instant::now();
        let value = receive_with_deadline(receiver, Duration::from_millis(20));

        assert!(value.is_none());
        assert!(started.elapsed() < Duration::from_millis(300));
    }

    #[test]
    fn an_unknown_rule_is_not_treated_as_absent() {
        let probe = FakeProbe::default();
        let rule = DetectionRule {
            kind: "mystery".into(),
            path: None,
            key: None,
            value_name: None,
            product_code: None,
            exists: None,
            equals: None,
            version: None,
        };

        let evaluation = evaluate_detection(&[rule], &probe);
        assert_eq!(evaluation.state, DetectionState::Unknown);
        assert!(!evaluation.results[0].detected);
        assert!(evaluation.results[0].detail.is_some());
    }

    #[test]
    fn a_version_rule_that_cannot_be_read_is_unknown() {
        let path = r"C:\Program Files\Vendor\tool.exe";
        let mut probe = FakeProbe::default();
        // The file exists but reports no version.
        probe.files.insert(path.into(), None);

        let evaluation = evaluate_detection(&[file_rule(path, Some("3.0"))], &probe);
        assert_eq!(evaluation.state, DetectionState::Unknown);
    }

    #[test]
    fn detects_a_file_at_or_above_a_version() {
        let path = r"C:\Program Files\Vendor\tool.exe";
        let mut probe = FakeProbe::default();
        probe.files.insert(path.into(), Some("3.2.1.0".into()));

        let evaluation = evaluate_detection(&[file_rule(path, Some("3.0"))], &probe);
        assert!(evaluation.detected);
        assert_eq!(evaluation.version.as_deref(), Some("3.2.1.0"));

        let evaluation = evaluate_detection(&[file_rule(path, Some("4.0"))], &probe);
        assert!(!evaluation.detected);
    }

    #[test]
    fn detection_is_an_and_across_rules() {
        let path = r"C:\Program Files\Vendor\tool.exe";
        let mut probe = FakeProbe::default();
        probe.files.insert(path.into(), None);
        probe.registry.insert(
            (r"HKLM\Software\Vendor".into(), Some("Version".into())),
            Some("3.0".into()),
        );
        probe
            .msi
            .push("8A69D345-D564-463C-AFF1-A69D9E530F96".into());

        let rules = vec![
            file_rule(path, None),
            registry_rule(r"HKLM\Software\Vendor", "Version", Some("3.0")),
            DetectionRule {
                kind: "msi".into(),
                path: None,
                key: None,
                value_name: None,
                product_code: Some("8A69D345-D564-463C-AFF1-A69D9E530F96".into()),
                exists: None,
                equals: None,
                version: None,
            },
        ];

        assert!(evaluate_detection(&rules, &probe).detected);

        let rules = vec![
            file_rule(path, None),
            registry_rule(r"HKLM\Software\Vendor", "Version", Some("4.0")),
        ];

        assert!(!evaluate_detection(&rules, &probe).detected);
    }

    #[test]
    fn an_absent_rule_requires_absence() {
        let mut probe = FakeProbe::default();
        probe.files.insert(r"C:\blocked.exe".into(), None);

        let mut rule = file_rule(r"C:\blocked.exe", None);
        rule.exists = Some(false);

        assert!(!evaluate_detection(&[rule.clone()], &probe).detected);

        probe.files.clear();
        assert!(evaluate_detection(&[rule], &probe).detected);
    }

    #[test]
    fn rejects_http_and_a_hash_mismatch_without_running_anything() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher {
            bytes: b"payload".to_vec(),
            ..Default::default()
        };
        let runner = FakeRunner::default();
        let probe = FakeProbe::default();

        let mut insecure = command("install");
        insecure.url = Some("http://cdn.example.test/tool.exe".into());

        let result = execute(&insecure, directory.path(), &probe, &fetcher, &runner);
        assert_eq!(result.outcome, "failed");
        assert!(result.detail.unwrap().contains("HTTPS"));
        assert!(runner.calls.borrow().is_empty());

        let mut mismatched = command("install");
        mismatched.sha256 = Some("00".repeat(32));

        let result = execute(&mismatched, directory.path(), &probe, &fetcher, &runner);
        assert_eq!(result.outcome, "failed");
        assert!(result.detail.unwrap().contains("hash does not match"));
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn verifies_runs_and_cleans_up_a_successful_install() {
        let directory = tempfile::tempdir().expect("temp dir");
        let bytes = b"package-bytes".to_vec();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let digest = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();

        // The fetcher writes the package, so the detection rule sees it only
        // after the install ran: pre-check is false, post-check is true.
        let detected_path = directory
            .path()
            .join("app_one")
            .join("tool.exe")
            .to_string_lossy()
            .into_owned();

        let mut command = command("install");
        command.sha256 = Some(digest);
        command.detection_rules = vec![file_rule(&detected_path, None)];

        let fetcher = FakeFetcher {
            bytes,
            ..Default::default()
        };
        let runner = FakeRunner {
            exit_code: Some(0),
            ..Default::default()
        };

        let result = execute(&command, directory.path(), &FsProbe, &fetcher, &runner);

        assert_eq!(result.outcome, "installed");
        assert_eq!(runner.calls.borrow().as_slice(), ["tool.exe /S"]);
        assert!(!directory.path().join("app_one").exists());
    }

    #[test]
    fn reboot_codes_succeed_with_a_reboot_flag() {
        let directory = tempfile::tempdir().expect("temp dir");
        let bytes = b"package-bytes".to_vec();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let detected_path = directory
            .path()
            .join("app_one")
            .join("tool.exe")
            .to_string_lossy()
            .into_owned();
        let mut command = command("install");
        command.sha256 = Some(
            hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );
        command.detection_rules = vec![file_rule(&detected_path, None)];

        let fetcher = FakeFetcher {
            bytes,
            ..Default::default()
        };
        let runner = FakeRunner {
            exit_code: Some(3010),
            ..Default::default()
        };

        let result = execute(&command, directory.path(), &FsProbe, &fetcher, &runner);
        assert_eq!(result.outcome, "installed");
        assert_eq!(result.reboot_required, Some(true));
    }

    #[test]
    fn a_reboot_before_detection_is_pending_not_a_failure() {
        let directory = tempfile::tempdir().expect("temp dir");
        let bytes = b"package-bytes".to_vec();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let mut command = command("install");
        command.sha256 = Some(
            hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        );

        let fetcher = FakeFetcher {
            bytes,
            ..Default::default()
        };
        let runner = FakeRunner {
            exit_code: Some(3010),
            ..Default::default()
        };
        // The installer exits 3010 but the rule still reports absent.
        let probe = FakeProbe::default();

        let result = execute(&command, directory.path(), &probe, &fetcher, &runner);

        assert_eq!(result.outcome, "pending-reboot");
        assert_eq!(result.reboot_required, Some(true));
    }

    #[test]
    fn an_uninstall_with_an_unknown_rule_is_unsupported_and_not_run() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher::default();
        let runner = FakeRunner::default();
        let probe = FakeProbe::default();
        let mut command = command("uninstall");
        command.url = None;
        command.sha256 = None;
        command.detection_rules = vec![DetectionRule {
            kind: "mystery".into(),
            path: None,
            key: None,
            value_name: None,
            product_code: None,
            exists: None,
            equals: None,
            version: None,
        }];

        let result = execute(&command, directory.path(), &probe, &fetcher, &runner);

        assert_eq!(result.outcome, "unsupported");
        assert!(runner.calls.borrow().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn reads_a_real_registry_value() {
        let value = SystemProbe.registry_value(
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            Some("ProductName"),
        );

        assert!(value.is_some_and(|value| !value.trim().is_empty()));
    }

    #[cfg(windows)]
    #[test]
    fn a_quoted_command_line_reaches_cmd_verbatim() {
        let directory = tempfile::tempdir().expect("temp dir");
        let subdirectory = directory.path().join("space dir");
        fs::create_dir(&subdirectory).expect("space dir");
        let script = subdirectory.join("probe.cmd");
        fs::write(
            &script,
            "@echo off\r\nif \"%~1\"==\"C:\\Program Files\\Y\" exit /b 7\r\nexit /b 3\r\n",
        )
        .expect("script");
        let command_line = format!("\"{}\" \"C:\\Program Files\\Y\"", script.display());
        let output = SystemRunner.run(&command_line, directory.path(), Duration::from_secs(10));

        // The old argument encoder escaped the quotes and returned a command
        // that did not match the expected argument, so the script exits 3.
        assert_eq!(
            output.exit_code,
            Some(7),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[cfg(windows)]
    #[test]
    fn a_hung_installer_tree_is_killed_at_the_deadline() {
        let directory = tempfile::tempdir().expect("temp dir");
        let started = Instant::now();
        let output = SystemRunner.run(
            "ping -n 30 127.0.0.1 >nul",
            directory.path(),
            Duration::from_secs(1),
        );

        assert!(output.timed_out);
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn an_uninstall_succeeds_only_when_detection_is_absent() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher::default();
        let runner = FakeRunner {
            exit_code: Some(0),
            ..Default::default()
        };
        let probe = FakeProbe::default();
        let mut command = command("uninstall");
        command.url = None;
        command.sha256 = None;

        let result = execute(&command, directory.path(), &probe, &fetcher, &runner);
        assert_eq!(result.outcome, "removed");

        let mut still_there = FakeProbe::default();
        still_there
            .files
            .insert(r"C:\Program Files\Vendor\tool.exe".into(), None);
        let result = execute(&command, directory.path(), &still_there, &fetcher, &runner);
        assert_eq!(result.outcome, "not-detected");
    }

    #[test]
    fn another_installer_in_progress_is_retryable() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher::default();
        let runner = FakeRunner {
            exit_code: Some(1618),
            ..Default::default()
        };
        let mut probe = FakeProbe::default();
        probe.files.insert(
            r"C:\Program Files\Vendor\tool.exe".into(),
            Some("3.1".into()),
        );
        let mut command = command("uninstall");
        command.url = None;
        command.sha256 = None;

        let result = execute(&command, directory.path(), &probe, &fetcher, &runner);
        assert_eq!(result.outcome, "failed");
        assert_eq!(result.retryable, Some(true));
    }

    #[test]
    fn per_user_installs_are_rejected() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher::default();
        let runner = FakeRunner::default();
        let mut command = command("install");
        command.context = "user".into();

        let result = execute(
            &command,
            directory.path(),
            &FakeProbe::default(),
            &fetcher,
            &runner,
        );
        assert_eq!(result.outcome, "failed");
        assert!(result.detail.unwrap().contains("SYSTEM"));
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn temp_directories_and_working_directories_stay_inside_the_package() {
        assert_eq!(temp_directory_name("app/one"), "app_one");
        assert_eq!(temp_directory_name("../.."), "_____");
        assert_eq!(temp_directory_name(""), "app");
        assert_eq!(temp_file_name("tool.exe"), "tool.exe");
        assert_eq!(temp_file_name(r"..\escape.exe"), "escape.exe");
        assert_eq!(temp_file_name(""), "package");

        let root = Path::new(r"C:\temp\app");
        assert_eq!(working_directory(root, None), Some(root.to_path_buf()));
        assert_eq!(working_directory(root, Some("bin")), Some(root.join("bin")));
        assert_eq!(working_directory(root, Some("..\\other")), None);
        assert_eq!(working_directory(root, Some(r"C:\Windows")), None);
    }

    #[test]
    fn a_command_line_json_round_trips() {
        let command = command("install");
        let json = serde_json::to_string(&command).expect("serialises");
        let decoded: Win32Command = serde_json::from_str(&json).expect("deserialises");

        assert_eq!(decoded.command_id, command.command_id);
        assert_eq!(decoded.success_exit_codes, vec![0]);
        assert_eq!(decoded.detection_rules.len(), 1);
    }

    #[test]
    fn an_install_already_detected_is_not_reinstalled() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher::default();
        let runner = FakeRunner::default();
        let mut probe = FakeProbe::default();
        probe.files.insert(
            r"C:\Program Files\Vendor\tool.exe".into(),
            Some("3.1".into()),
        );

        let result = execute(
            &command("install"),
            directory.path(),
            &probe,
            &fetcher,
            &runner,
        );

        assert_eq!(result.outcome, "installed");
        assert_eq!(result.version.as_deref(), Some("3.1"));
        assert!(result.detail.unwrap().contains("already report"));
        assert!(fetcher.calls.borrow().is_empty());
        assert!(runner.calls.borrow().is_empty());
    }

    #[test]
    fn an_uninstall_already_absent_is_not_run() {
        let directory = tempfile::tempdir().expect("temp dir");
        let fetcher = FakeFetcher::default();
        let runner = FakeRunner::default();
        let probe = FakeProbe::default();
        let mut command = command("uninstall");
        command.url = None;
        command.sha256 = None;

        let result = execute(&command, directory.path(), &probe, &fetcher, &runner);

        assert_eq!(result.outcome, "removed");
        assert!(runner.calls.borrow().is_empty());
    }
}

/// Configuration the agent reads to reach its device channel.
///
/// The Windows build has no installed profile store yet, so the server URL and
/// device bearer token are provisioned as environment variables by whatever
/// installs the binary. Without both the worker stays off and nothing is
/// polled: the daemon never invents a server or a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfig {
    pub server_url: String,
    pub device_token: String,
}

pub const SERVER_URL_ENV: &str = "MATTRAX_SERVER_URL";
pub const DEVICE_TOKEN_ENV: &str = "MATTRAX_DEVICE_TOKEN";
pub const SYNC_PATH: &str = "/api/v1/windows-agent/apps";
pub const RESULT_PATH: &str = "/api/v1/windows-agent/apps/results";
pub const WORKER_POLL_INTERVAL: Duration = Duration::from_secs(30);

pub fn config_from_env() -> Option<AgentConfig> {
    let server_url = std::env::var(SERVER_URL_ENV).ok()?.trim().to_owned();
    let device_token = std::env::var(DEVICE_TOKEN_ENV).ok()?.trim().to_owned();

    if !is_https_url(&server_url) || device_token.is_empty() {
        return None;
    }

    Some(AgentConfig {
        server_url,
        device_token,
    })
}

pub fn endpoint(server_url: &str, path: &str) -> String {
    format!("{}{}", server_url.trim_end_matches('/'), path)
}

#[derive(Debug, Deserialize)]
struct SyncResponse {
    #[serde(default)]
    commands: Vec<Win32Command>,
}

fn curl_request(arguments: &[String], body: Option<&[u8]>) -> Result<Vec<u8>, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("curl")
        .args(arguments)
        .stdin(if body.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start curl: {error}"))?;

    if let Some(body) = body {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(body)
                .map_err(|error| format!("could not write the request body: {error}"))?;
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|error| format!("could not wait for curl: {error}"))?;

    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(500)
            .collect())
    }
}

fn auth_arguments(server_url: &str, device_token: &str, path: &str) -> Vec<String> {
    [
        "--fail",
        "--silent",
        "--show-error",
        "--connect-timeout",
        "10",
        "--max-time",
        "60",
        "-H",
        "accept: application/json",
        "-H",
        &format!("authorization: Bearer {device_token}"),
        &endpoint(server_url, path),
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Fetch the pending commands for this device.
pub fn sync_commands(config: &AgentConfig) -> Result<Vec<Win32Command>, String> {
    let arguments = auth_arguments(&config.server_url, &config.device_token, SYNC_PATH);
    let body = curl_request(&arguments, None)?;
    let response: SyncResponse = serde_json::from_slice(&body)
        .map_err(|error| format!("the command response was unreadable: {error}"))?;

    Ok(response.commands)
}

/// Post one result. Every command ends here, including a failed attempt.
pub fn report_result(config: &AgentConfig, result: &ExecutionResult) -> Result<(), String> {
    let body = serde_json::to_vec(result)
        .map_err(|error| format!("could not encode the result: {error}"))?;
    let mut arguments = auth_arguments(&config.server_url, &config.device_token, RESULT_PATH);

    // Replace the GET default with the POST shape.
    let insert_at = arguments.len().saturating_sub(1);
    arguments.splice(
        insert_at..insert_at,
        [
            "-X".to_owned(),
            "POST".to_owned(),
            "-H".to_owned(),
            "content-type: application/json".to_owned(),
            "--data-binary".to_owned(),
            "@-".to_owned(),
        ],
    );

    curl_request(&arguments, Some(&body)).map(|_| ())
}

/// Sync, execute and report one round. Returns how many commands were run.
pub fn run_once(config: &AgentConfig) -> Result<usize, String> {
    let commands = sync_commands(config)?;
    let mut ran = 0;

    for command in &commands {
        let result = run_live(command);
        report_result(config, &result)?;
        ran += 1;
    }

    Ok(ran)
}

/// Start the Windows-only polling worker. Off Windows this is a no-op thread
/// so the daemon loop keeps the same shape on every platform.
pub fn start_worker(config: Option<AgentConfig>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(config) = config else {
            return;
        };

        let logger = crate::logging::Logger::system();

        loop {
            match run_once(&config) {
                Ok(0) => {}
                Ok(count) => logger.log(format!("win32: ran {count} application command(s)")),
                Err(error) => logger.log(format!("win32: command poll failed: {error}")),
            }

            std::thread::sleep(WORKER_POLL_INTERVAL);
        }
    })
}

/// Read one command JSON from stdin, execute it and print the result JSON.
/// The hidden agent subcommand uses this, which keeps the execution path
/// testable without a server.
pub fn run_from_stdin() -> u8 {
    use std::io::Read;

    let mut input = String::new();

    if let Err(error) = std::io::stdin().read_to_string(&mut input) {
        eprintln!("mattraxd: could not read the command: {error}");
        return 2;
    }

    let command: Win32Command = match serde_json::from_str(&input) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("mattraxd: the command JSON is invalid: {error}");
            return 2;
        }
    };

    let result = run_live(&command);

    match serde_json::to_string(&result) {
        Ok(json) => {
            println!("{json}");
            0
        }
        Err(error) => {
            eprintln!("mattraxd: could not encode the result: {error}");
            2
        }
    }
}
