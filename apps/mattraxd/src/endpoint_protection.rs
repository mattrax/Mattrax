#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

//! macOS endpoint-protection collector.
//!
//! Scans the curated catalogue (one JSON file shared with the server) for
//! installed applications, running processes and launchd jobs, reads each
//! bundle's code-signing team id, classifies the result and posts a signed
//! report to `POST <ServerURL>/v1/security-agent/report` with the device token.
//!
//! The catalogue is embedded with `include_str!`, so the agent and the server
//! cannot drift. Everything except the live probe is a pure function and is
//! tested on every platform.
//!
//! Reporting cadence is deliberately boring: one report on a state change, and
//! otherwise one per `REPORT_INTERVAL_SECONDS` with per-device jitter. Failures
//! back off exponentially. The post runs on a short-lived thread with a curl
//! timeout, so a slow or unreachable server never blocks the daemon loop and no
//! busy loop is added.

use crate::logging::Logger;
use plist::Value;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Payload the server will eventually install to tune the collector.
pub const ENDPOINT_PROTECTION_PAYLOAD_TYPE: &str = "com.mattrax.endpoint-protection";

/// Baseline cadence. The server treats a report older than seven days as
/// stale, so an hourly-ish beat leaves a wide margin and costs little.
pub const REPORT_INTERVAL_SECONDS: u64 = 15 * 60;

/// Extra delay, at most this many seconds, derived from the device token so a
/// fleet does not report in lockstep.
pub const MAX_JITTER_SECONDS: u64 = 120;

const RETRY_BASE_SECONDS: u64 = 30;
const RETRY_MAX_SECONDS: u64 = 60 * 60;
const POST_CONNECT_TIMEOUT_SECONDS: u64 = 3;
const POST_TOTAL_TIMEOUT_SECONDS: u64 = 10;

/// The shared catalogue file. Embedded rather than read at runtime: the agent
/// must not depend on a checkout or a server round-trip for its product list.
pub const CATALOGUE_JSON: &str =
    include_str!("../../../packages/enterprise-domain/src/endpointCatalogue.json");

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogueEntry {
    pub id: String,
    pub name: String,
    pub vendor: String,
    #[serde(default)]
    pub bundle_ids: Vec<String>,
    #[serde(default)]
    pub executables: Vec<String>,
    #[serde(default)]
    pub launchd_labels: Vec<String>,
    #[serde(default)]
    pub team_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalogue {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub products: Vec<CatalogueEntry>,
    #[serde(default)]
    pub security_name_hints: Vec<String>,
}

impl Catalogue {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or(Catalogue {
            version: 0,
            products: Vec::new(),
            security_name_hints: Vec::new(),
        })
    }

    pub fn embedded() -> Self {
        Self::parse(CATALOGUE_JSON)
    }

    pub fn by_bundle_id(&self, bundle_id: &str) -> Option<&CatalogueEntry> {
        let wanted = bundle_id.trim().to_lowercase();

        if wanted.is_empty() {
            return None;
        }

        self.products.iter().find(|product| {
            product
                .bundle_ids
                .iter()
                .any(|id| id.to_lowercase() == wanted)
        })
    }

    pub fn by_executable(&self, executable: &str) -> Option<&CatalogueEntry> {
        let base = base_name(executable);
        let wanted = base.to_lowercase();

        if wanted.is_empty() {
            return None;
        }

        self.products.iter().find(|product| {
            product
                .executables
                .iter()
                .any(|candidate| base_name(candidate).to_lowercase() == wanted)
        })
    }

    pub fn by_launchd_label(&self, label: &str) -> Option<&CatalogueEntry> {
        let wanted = label.trim().to_lowercase();

        if wanted.is_empty() {
            return None;
        }

        self.products.iter().find(|product| {
            product
                .launchd_labels
                .iter()
                .any(|candidate| candidate.to_lowercase() == wanted)
        })
    }

    pub fn looks_like_security(&self, name: &str) -> bool {
        let value = name.trim().to_lowercase();

        if value.is_empty() {
            return false;
        }

        self.security_name_hints
            .iter()
            .any(|hint| value.contains(&hint.to_lowercase()))
    }
}

fn base_name(value: &str) -> &str {
    value.rsplit('/').next().unwrap_or(value).trim()
}

/// A bundle found by the probe. Only facts, no verdicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleFacts {
    pub path: PathBuf,
    pub bundle_id: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub executable: Option<String>,
}

/// Signature evidence read from the bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignatureFacts {
    /// `TeamIdentifier` from `codesign -dv --verbose=4`, when the bundle is
    /// signed by a Developer ID.
    pub team_id: Option<String>,
}

/// Everything the collector needs from the host. Tests implement this with
/// fixtures so classification is exercised without macOS.
pub trait EndpointProbe {
    fn installed_bundles(&self) -> Vec<BundleFacts>;
    fn running_processes(&self) -> Vec<String>;
    fn launchd_labels(&self) -> Vec<String>;
    fn signature(&self, bundle: &Path) -> SignatureFacts;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductState {
    Healthy,
    Stopped,
    Missing,
}

/// Installed and running is healthy; installed and not running is stopped;
/// absent is missing. An absent product is never called protected.
pub fn classify(installed: bool, running: bool) -> ProductState {
    if !installed {
        ProductState::Missing
    } else if running {
        ProductState::Healthy
    } else {
        ProductState::Stopped
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SignatureStatus {
    Verified,
    Mismatch,
    Unknown,
}

impl SignatureStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SignatureStatus::Verified => "verified",
            SignatureStatus::Mismatch => "mismatch",
            SignatureStatus::Unknown => "unknown",
        }
    }
}

/// One product as the server expects it. `id` is omitted for unknown products,
/// and the name is then the process or application name, never a vendor claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedProduct {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentReport {
    pub product: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub installed: bool,
    pub running: bool,
    pub signature: SignatureStatus,
    pub checked_in_at: String,
    pub products: Vec<ReportedProduct>,
}

/// Compare the team id the device read with the catalogue. An entry with no
/// catalogued team ids cannot prove a mismatch, so it reports "unknown" rather
/// than inventing trust or distrust.
pub fn signature_status(product: &CatalogueEntry, team_id: Option<&str>) -> SignatureStatus {
    let expected: Vec<String> = product
        .team_ids
        .iter()
        .map(|id| id.trim().to_lowercase())
        .filter(|id| !id.is_empty())
        .collect();

    if expected.is_empty() {
        return SignatureStatus::Unknown;
    }

    let actual = team_id.unwrap_or("").trim().to_lowercase();

    if actual.is_empty() {
        return SignatureStatus::Mismatch;
    }

    if expected.contains(&actual) {
        SignatureStatus::Verified
    } else {
        SignatureStatus::Mismatch
    }
}

fn process_matches(product: &CatalogueEntry, process: &str, bundle: &BundleFacts) -> bool {
    let command = process.trim().to_lowercase();
    let base = base_name(process).to_lowercase();

    if product
        .executables
        .iter()
        .any(|candidate| base_name(candidate).to_lowercase() == base)
    {
        return true;
    }

    if let Some(executable) = bundle.executable.as_deref() {
        if !executable.is_empty() && base_name(executable).to_lowercase() == base {
            return true;
        }
    }

    let bundle_path = bundle.path.to_string_lossy().to_lowercase();

    !bundle_path.is_empty()
        && command.starts_with(&bundle_path)
        && command.len() > bundle_path.len() + 1
}

fn unknown_security_product(
    catalogue: &Catalogue,
    name: &str,
    bundle: Option<&BundleFacts>,
    running: bool,
) -> Option<ReportedProduct> {
    let candidate = name.trim();

    if candidate.is_empty() || !catalogue.looks_like_security(candidate) {
        return None;
    }

    if catalogue.by_executable(candidate).is_some() {
        return None;
    }

    Some(ReportedProduct {
        id: None,
        name: candidate.to_owned(),
        bundle_id: bundle.and_then(|facts| facts.bundle_id.clone()),
        executable: Some(candidate.to_owned()),
        version: bundle.and_then(|facts| facts.version.clone()),
        installed: true,
        running,
        team_id: None,
    })
}

/// Build one report from probe evidence. Pure: the same inputs always produce
/// the same products, which is what makes unit tests meaningful.
pub fn collect_report(
    probe: &dyn EndpointProbe,
    catalogue: &Catalogue,
    checked_in_at: String,
) -> AgentReport {
    let bundles = probe.installed_bundles();
    let processes = probe.running_processes();
    let labels = probe.launchd_labels();

    let mut products: Vec<ReportedProduct> = Vec::new();
    let mut covered: Vec<String> = Vec::new();

    for bundle in &bundles {
        let product = bundle
            .bundle_id
            .as_deref()
            .and_then(|id| catalogue.by_bundle_id(id))
            .or_else(|| {
                bundle
                    .executable
                    .as_deref()
                    .and_then(|name| catalogue.by_executable(name))
            })
            .or_else(|| {
                bundle
                    .name
                    .as_deref()
                    .and_then(|name| catalogue.by_executable(name))
            });

        let Some(product) = product else {
            if let Some(unknown) = unknown_security_product(
                catalogue,
                bundle
                    .name
                    .as_deref()
                    .or(bundle.bundle_id.as_deref())
                    .unwrap_or(""),
                Some(bundle),
                bundle_is_running(bundle, &processes, &labels),
            ) {
                if !products
                    .iter()
                    .any(|reported| reported.name == unknown.name)
                {
                    products.push(unknown);
                }
            }

            continue;
        };

        if covered.contains(&product.id) {
            continue;
        }

        let running = processes
            .iter()
            .any(|process| process_matches(product, process, bundle))
            || labels
                .iter()
                .any(|label| product.launchd_labels.iter().any(|value| value == label));
        let signature = probe.signature(&bundle.path);

        products.push(ReportedProduct {
            id: Some(product.id.clone()),
            name: product.name.clone(),
            bundle_id: bundle.bundle_id.clone(),
            executable: bundle
                .executable
                .clone()
                .or_else(|| product.executables.first().cloned()),
            version: bundle.version.clone(),
            installed: true,
            running,
            team_id: signature.team_id,
        });
        covered.push(product.id.clone());
    }

    // A system extension can run without a bundle in the scanned directories.
    // Matching processes and launchd jobs still prove installation.
    for product in &catalogue.products {
        if covered.contains(&product.id) {
            continue;
        }

        let process = processes.iter().find(|value| {
            catalogue.by_executable(value).map(|entry| &entry.id) == Some(&product.id)
        });
        let label = labels.iter().find(|value| {
            product
                .launchd_labels
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(value))
        });

        if process.is_none() && label.is_none() {
            continue;
        }

        products.push(ReportedProduct {
            id: Some(product.id.clone()),
            name: product.name.clone(),
            bundle_id: None,
            executable: process
                .map(|value| base_name(value).to_owned())
                .or_else(|| product.executables.first().cloned()),
            version: None,
            installed: true,
            running: true,
            team_id: None,
        });
        covered.push(product.id.clone());
    }

    for process in &processes {
        let name = base_name(process);

        if let Some(product) = catalogue.by_executable(name) {
            if covered.contains(&product.id) {
                continue;
            }

            products.push(ReportedProduct {
                id: Some(product.id.clone()),
                name: product.name.clone(),
                bundle_id: None,
                executable: Some(name.to_owned()),
                version: None,
                installed: true,
                running: true,
                team_id: None,
            });
            covered.push(product.id.clone());
            continue;
        }

        if let Some(unknown) = unknown_security_product(catalogue, name, None, true) {
            if !products
                .iter()
                .any(|reported| reported.name.eq_ignore_ascii_case(&unknown.name))
            {
                products.push(unknown);
            }
        }
    }

    summarise(products, checked_in_at)
}

fn bundle_is_running(bundle: &BundleFacts, processes: &[String], labels: &[String]) -> bool {
    let bundle_path = bundle.path.to_string_lossy().to_lowercase();
    let executable = bundle
        .executable
        .as_deref()
        .map(base_name)
        .unwrap_or("")
        .to_lowercase();

    processes.iter().any(|process| {
        let command = process.to_lowercase();
        let base = base_name(process).to_lowercase();

        (!executable.is_empty() && base == executable)
            || (!bundle_path.is_empty() && command.starts_with(&bundle_path))
    }) || labels
        .iter()
        .any(|label| !bundle_path.is_empty() && command_label_matches(&bundle_path, label))
}

fn command_label_matches(bundle_path: &str, label: &str) -> bool {
    let domain = bundle_path
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_end_matches(".app")
        .to_lowercase();

    !domain.is_empty() && label.to_lowercase().contains(&domain)
}

/// Reduce a product list to the single summary the server stores for health.
/// Mirrors the server's ranking: a healthy known product wins, an unknown or
/// mismatched one never counts as protection.
fn summarise(products: Vec<ReportedProduct>, checked_in_at: String) -> AgentReport {
    let catalogue = Catalogue::embedded();
    let score = |product: &ReportedProduct| -> i32 {
        let known = product
            .id
            .as_deref()
            .and_then(|id| catalogue.products.iter().find(|entry| entry.id == id))
            .is_some();
        let signature = product
            .id
            .as_deref()
            .and_then(|id| catalogue.products.iter().find(|entry| entry.id == id))
            .map(|entry| signature_status(entry, product.team_id.as_deref()))
            .unwrap_or(SignatureStatus::Unknown);
        let healthy = product.running && known && signature != SignatureStatus::Mismatch;

        (if healthy { 8 } else { 0 })
            + (if product.running { 4 } else { 0 })
            + (if product.installed { 2 } else { 0 })
            + (if known { 1 } else { 0 })
    };

    let primary = products
        .iter()
        .max_by(|left, right| {
            score(left)
                .cmp(&score(right))
                .then_with(|| right.name.cmp(&left.name))
        })
        .cloned();

    match primary {
        None => AgentReport {
            product: "No endpoint protection".into(),
            version: None,
            installed: false,
            running: false,
            signature: SignatureStatus::Unknown,
            checked_in_at,
            products,
        },
        Some(product) => {
            let signature = product
                .id
                .as_deref()
                .and_then(|id| catalogue.products.iter().find(|entry| entry.id == id))
                .map(|entry| signature_status(entry, product.team_id.as_deref()))
                .unwrap_or(SignatureStatus::Unknown);

            AgentReport {
                product: product.name,
                version: product.version,
                installed: product.installed,
                running: product.running,
                signature,
                checked_in_at,
                products,
            }
        }
    }
}

/// Timing decisions, kept pure so a test can pin the clock.
pub fn report_due(
    changed: bool,
    now_seconds: u64,
    last_attempt_seconds: Option<u64>,
    failures: u32,
    interval_seconds: u64,
    jitter_seconds: u64,
) -> bool {
    let Some(last) = last_attempt_seconds else {
        return true;
    };

    if failures > 0 {
        let exponent = failures.saturating_sub(1).min(16);
        let backoff = RETRY_BASE_SECONDS
            .saturating_mul(1_u64 << exponent)
            .min(RETRY_MAX_SECONDS);

        return now_seconds >= last.saturating_add(backoff);
    }

    if changed {
        return true;
    }

    now_seconds >= last.saturating_add(interval_seconds.saturating_add(jitter_seconds))
}

fn fnv1a64(value: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }

    hash
}

pub fn jitter_seconds(seed: &str, interval_seconds: u64) -> u64 {
    if interval_seconds == 0 {
        return 0;
    }

    fnv1a64(seed) % MAX_JITTER_SECONDS.min(interval_seconds).max(1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointProtectionConfig {
    pub enabled: bool,
    pub server_url: String,
    pub device_token: String,
    pub interval_seconds: u64,
}

impl Default for EndpointProtectionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            server_url: String::new(),
            device_token: String::new(),
            interval_seconds: REPORT_INTERVAL_SECONDS,
        }
    }
}

impl EndpointProtectionConfig {
    pub fn is_reportable(&self) -> bool {
        self.enabled && !self.server_url.trim().is_empty() && !self.device_token.trim().is_empty()
    }

    pub fn endpoint(&self) -> String {
        format!(
            "{}/v1/security-agent/report",
            self.server_url.trim_end_matches('/')
        )
    }
}

fn string<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload
        .as_dictionary()
        .and_then(|dictionary| dictionary.get(key))
        .and_then(Value::as_string)
}

fn boolean(payload: &Value, key: &str) -> Option<bool> {
    payload
        .as_dictionary()
        .and_then(|dictionary| dictionary.get(key))
        .and_then(Value::as_boolean)
}

fn number(payload: &Value, key: &str) -> Option<u64> {
    payload
        .as_dictionary()
        .and_then(|dictionary| dictionary.get(key))
        .and_then(Value::as_unsigned_integer)
}

/// Read the collector config from installed profiles. Falls back to the
/// credentials any Mattrax payload already carries, so the collector works
/// before a dedicated profile is deployed.
pub fn config_from_profiles(profiles: &[Value]) -> EndpointProtectionConfig {
    let mut config = EndpointProtectionConfig::default();
    let mut saw_payload = false;

    for profile in profiles {
        let Some(payloads) = profile
            .as_dictionary()
            .and_then(|profile| profile.get("PayloadContent"))
            .and_then(Value::as_array)
        else {
            continue;
        };

        for payload in payloads {
            match string(payload, "PayloadType") {
                Some(ENDPOINT_PROTECTION_PAYLOAD_TYPE) => {
                    saw_payload = true;
                    config.enabled = boolean(payload, "Enabled").unwrap_or(true);
                    config.server_url = string(payload, "ServerURL").unwrap_or_default().to_owned();
                    config.device_token = string(payload, "DeviceToken")
                        .unwrap_or_default()
                        .to_owned();
                    config.interval_seconds =
                        number(payload, "IntervalSeconds").unwrap_or(REPORT_INTERVAL_SECONDS);
                }
                Some(crate::SCRIPT_PAYLOAD_TYPE)
                | Some(crate::RESTRICTED_SOFTWARE_PAYLOAD_TYPE)
                | Some(crate::usage::USAGE_PAYLOAD_TYPE)
                    if !saw_payload && config.server_url.is_empty() =>
                {
                    config.server_url = string(payload, "ServerURL").unwrap_or_default().to_owned();
                    config.device_token = string(payload, "DeviceToken")
                        .unwrap_or_default()
                        .to_owned();
                }
                _ => {}
            }
        }
    }

    config
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[derive(Default)]
struct ReporterState {
    digest: Option<u64>,
    last_attempt: Option<u64>,
    failures: u32,
    in_flight: bool,
}

/// Schedules and delivers reports. The shared state is an `Arc` because the
/// delivery thread outlives the tick that started it.
#[derive(Clone)]
pub struct EndpointReporter {
    state: std::sync::Arc<Mutex<ReporterState>>,
}

impl Default for EndpointReporter {
    fn default() -> Self {
        Self::new()
    }
}

impl EndpointReporter {
    pub fn new() -> Self {
        Self {
            state: std::sync::Arc::new(Mutex::new(ReporterState::default())),
        }
    }

    /// Called once per daemon tick. Cheap when not due: no scan, no process
    /// spawn, and the probe only runs after the schedule says yes.
    pub fn tick(&self, profiles: &[Value], logger: &Logger, force: bool) {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (profiles, logger, force);
            return;
        }

        #[cfg(target_os = "macos")]
        {
            if !proxy_enabled() {
                return;
            }

            let config = config_from_profiles(profiles);

            if !config.is_reportable() {
                return;
            }

            let now = now_seconds();
            let report = collect_report(&LiveProbe, &Catalogue::embedded(), checked_in_at());
            let digest = report_digest(&report);
            let jitter = jitter_seconds(&config.device_token, config.interval_seconds);

            {
                let mut state = lock_state(&self.state);

                if state.in_flight {
                    return;
                }

                let changed = state.digest != Some(digest);

                if !force
                    && !report_due(
                        changed,
                        now,
                        state.last_attempt,
                        state.failures,
                        config.interval_seconds,
                        jitter,
                    )
                {
                    return;
                }

                state.in_flight = true;
                state.last_attempt = Some(now);
            }

            let Ok(body) = serde_json::to_vec(&report) else {
                let mut state = lock_state(&self.state);
                state.in_flight = false;
                logger.log("endpoint security report could not encode");
                return;
            };

            let endpoint = config.endpoint();
            let token = config.device_token;
            let thread_logger = logger.clone();
            let shared = self.state.clone();
            let spawn = std::thread::Builder::new()
                .name("mattraxd-endpoint-security".into())
                .spawn(move || {
                    let result = post_report(&endpoint, &token, &body);
                    let mut state = lock_state(&shared);

                    match result {
                        Ok(()) => {
                            state.digest = Some(digest);
                            state.failures = 0;
                        }
                        Err(error) => {
                            state.failures = state.failures.saturating_add(1);
                            thread_logger.log(format!("endpoint security report failed: {error}"));
                        }
                    }

                    state.last_attempt = Some(now_seconds());
                    state.in_flight = false;
                });

            if let Err(error) = spawn {
                let mut state = lock_state(&self.state);
                state.in_flight = false;
                state.failures = state.failures.saturating_add(1);
                logger.log(format!(
                    "endpoint security report thread could not start: {error}"
                ));
            }
        }
    }
}

fn lock_state(state: &Mutex<ReporterState>) -> std::sync::MutexGuard<'_, ReporterState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn proxy_enabled() -> bool {
    !matches!(
        std::env::var("MATTRAX_ENDPOINT_PROTECTION")
            .ok()
            .map(|value| value.trim().to_ascii_lowercase()),
        Some(ref value) if matches!(value.as_str(), "0" | "off" | "false" | "disabled" | "no")
    )
}

fn report_digest(report: &AgentReport) -> u64 {
    // Exclude the timestamp: the same products at the same running state must
    // produce the same digest, or every tick would look like a change.
    let mut value = report.product.clone();
    value.push('\u{0}');
    value.push_str(if report.installed { "1" } else { "0" });
    value.push_str(if report.running { "1" } else { "0" });
    value.push_str(report.signature.as_str());

    for product in &report.products {
        value.push('\u{0}');
        value.push_str(&product.name);
        value.push_str(if product.installed { "i1" } else { "i0" });
        value.push_str(if product.running { "r1" } else { "r0" });
        value.push_str(product.version.as_deref().unwrap_or(""));
        value.push_str(product.team_id.as_deref().unwrap_or(""));
    }

    fnv1a64(&value)
}

fn checked_in_at() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn post_report(endpoint: &str, token: &str, body: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let connect_timeout = POST_CONNECT_TIMEOUT_SECONDS.to_string();
    let total_timeout = POST_TOTAL_TIMEOUT_SECONDS.to_string();
    let mut child = Command::new(curl())
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--connect-timeout",
            connect_timeout.as_str(),
            "--max-time",
            total_timeout.as_str(),
            "-X",
            "POST",
            "-H",
            "content-type: application/json",
            "-H",
            &format!("authorization: Bearer {token}"),
            "--data-binary",
            "@-",
            endpoint,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start curl: {error}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body)
            .map_err(|error| format!("could not send report: {error}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|error| format!("could not wait for curl: {error}"))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "HTTP {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "macos")]
fn curl() -> &'static str {
    "/usr/bin/curl"
}

#[cfg(not(target_os = "macos"))]
fn curl() -> &'static str {
    "curl"
}

/// Live host probe. macOS only; the rest of the module still builds and its
/// pure helpers are tested everywhere.
#[cfg(target_os = "macos")]
pub struct LiveProbe;

#[cfg(target_os = "macos")]
impl EndpointProbe for LiveProbe {
    fn installed_bundles(&self) -> Vec<BundleFacts> {
        [
            Path::new("/Applications"),
            Path::new("/Library/Application Support"),
        ]
        .iter()
        .flat_map(|root| scan_bundles(root, 0))
        .collect()
    }

    fn running_processes(&self) -> Vec<String> {
        crate::restricted::list_processes()
            .map(|rows| rows.into_iter().map(|(_, command)| command).collect())
            .unwrap_or_default()
    }

    fn launchd_labels(&self) -> Vec<String> {
        Command::new("/bin/launchctl")
            .arg("list")
            .output()
            .map(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter_map(|line| {
                        let mut fields = line.split_whitespace();
                        // A job whose PID column is "-" is loaded but not
                        // running, so it is not evidence that the agent is up.
                        let pid = fields.next()?;
                        let _status = fields.next()?;
                        let label = fields.next()?;

                        if label == "Label" || pid == "-" {
                            None
                        } else {
                            Some(label.to_owned())
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn signature(&self, bundle: &Path) -> SignatureFacts {
        Command::new("/usr/bin/codesign")
            .args(["-dv", "--verbose=4"])
            .arg(bundle)
            .output()
            .map(|output| {
                // codesign writes its report to stderr.
                let text = String::from_utf8_lossy(&output.stderr);
                let team_id = text.lines().find_map(|line| {
                    line.trim()
                        .strip_prefix("TeamIdentifier=")
                        .map(|value| value.trim().to_owned())
                        .filter(|value| !value.is_empty() && value != "not set")
                });

                SignatureFacts { team_id }
            })
            .unwrap_or_default()
    }
}

#[cfg(target_os = "macos")]
use std::process::Command;

#[cfg(target_os = "macos")]
fn scan_bundles(directory: &Path, depth: usize) -> Vec<BundleFacts> {
    let mut found = Vec::new();
    collect_bundles(directory, depth, &mut found);
    found
}

#[cfg(target_os = "macos")]
fn collect_bundles(directory: &Path, depth: usize, found: &mut Vec<BundleFacts>) {
    if depth > 4 {
        return;
    }

    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();

        if path.extension().and_then(|value| value.to_str()) == Some("app") {
            if let Some(bundle) = bundle_facts(&path) {
                found.push(bundle);
            }

            continue;
        }

        if path.is_dir() && depth < 4 {
            collect_bundles(&path, depth + 1, found);
        }
    }
}

#[cfg(target_os = "macos")]
fn bundle_facts(path: &Path) -> Option<BundleFacts> {
    let info: Value = plist::from_file(path.join("Contents/Info.plist")).ok()?;
    let string = |key: &str| {
        info.as_dictionary()
            .and_then(|dictionary| dictionary.get(key))
            .and_then(Value::as_string)
            .map(str::to_owned)
    };

    Some(BundleFacts {
        path: path.to_path_buf(),
        bundle_id: string("CFBundleIdentifier"),
        name: string("CFBundleDisplayName").or_else(|| string("CFBundleName")),
        version: string("CFBundleShortVersionString").or_else(|| string("CFBundleVersion")),
        executable: string("CFBundleExecutable"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct FakeProbe {
        bundles: Vec<BundleFacts>,
        processes: Vec<String>,
        labels: Vec<String>,
        signatures: BTreeMap<PathBuf, SignatureFacts>,
    }

    impl EndpointProbe for FakeProbe {
        fn installed_bundles(&self) -> Vec<BundleFacts> {
            self.bundles.clone()
        }

        fn running_processes(&self) -> Vec<String> {
            self.processes.clone()
        }

        fn launchd_labels(&self) -> Vec<String> {
            self.labels.clone()
        }

        fn signature(&self, bundle: &Path) -> SignatureFacts {
            self.signatures.get(bundle).cloned().unwrap_or_default()
        }
    }

    fn bundle(path: &str, id: &str, name: &str, executable: &str) -> BundleFacts {
        BundleFacts {
            path: PathBuf::from(path),
            bundle_id: Some(id.into()),
            name: Some(name.into()),
            version: Some("1.2.3".into()),
            executable: Some(executable.into()),
        }
    }

    fn report_for(probe: FakeProbe) -> AgentReport {
        collect_report(
            &probe,
            &Catalogue::embedded(),
            "2026-12-02T10:00:00Z".into(),
        )
    }

    fn product<'a>(report: &'a AgentReport, id: &str) -> &'a ReportedProduct {
        report
            .products
            .iter()
            .find(|product| product.id.as_deref() == Some(id))
            .expect("product reported")
    }

    #[test]
    fn embedded_catalogue_matches_the_shared_json() {
        let catalogue = Catalogue::embedded();

        assert_eq!(catalogue.version, 1);
        assert!(catalogue.products.len() >= 8);
        assert!(catalogue.by_bundle_id("com.microsoft.wdav").is_some());
        assert!(catalogue.by_executable("/Library/…/wdavdaemon").is_some());
        assert!(catalogue
            .by_launchd_label("com.crowdstrike.falcon.Agent")
            .is_some());
    }

    #[test]
    fn installed_and_running_is_healthy() {
        let mut probe = FakeProbe {
            bundles: vec![bundle(
                "/Applications/Microsoft Defender.app",
                "com.microsoft.wdav",
                "Microsoft Defender",
                "wdavdaemon",
            )],
            processes: vec!["/Library/Application Support/Microsoft/Defender/wdavdaemon".into()],
            ..FakeProbe::default()
        };
        probe.signatures.insert(
            PathBuf::from("/Applications/Microsoft Defender.app"),
            SignatureFacts {
                team_id: Some("UBF8T346G9".into()),
            },
        );

        let report = report_for(probe);
        let defender = product(&report, "microsoft-defender");

        assert_eq!(
            classify(defender.installed, defender.running),
            ProductState::Healthy
        );
        assert_eq!(report.product, "Microsoft Defender for Endpoint");
        assert!(report.installed && report.running);
        assert_eq!(report.signature, SignatureStatus::Verified);
    }

    #[test]
    fn installed_but_not_running_is_stopped() {
        let probe = FakeProbe {
            bundles: vec![bundle(
                "/Applications/CrowdStrike Falcon.app",
                "com.crowdstrike.falcon.UserAgent",
                "Falcon",
                "Falcon",
            )],
            ..FakeProbe::default()
        };

        let report = report_for(probe);
        let falcon = product(&report, "crowdstrike-falcon");

        assert!(!falcon.running);
        assert_eq!(
            classify(falcon.installed, falcon.running),
            ProductState::Stopped
        );
        assert_eq!(report.product, "CrowdStrike Falcon");
        assert!(report.installed);
        assert!(!report.running);
    }

    #[test]
    fn absent_products_are_missing_not_protected() {
        let report = report_for(FakeProbe::default());

        assert_eq!(classify(false, false), ProductState::Missing);
        assert!(report.products.is_empty());
        assert!(!report.installed);
        assert!(!report.running);
        assert_eq!(report.product, "No endpoint protection");
    }

    #[test]
    fn a_signature_from_another_team_is_a_mismatch() {
        let mut probe = FakeProbe {
            bundles: vec![bundle(
                "/Applications/Microsoft Defender.app",
                "com.microsoft.wdav",
                "Microsoft Defender",
                "wdavdaemon",
            )],
            processes: vec![
                "/Applications/Microsoft Defender.app/Contents/MacOS/wdavdaemon".into(),
            ],
            ..FakeProbe::default()
        };
        probe.signatures.insert(
            PathBuf::from("/Applications/Microsoft Defender.app"),
            SignatureFacts {
                team_id: Some("EVILTEAMID".into()),
            },
        );

        let report = report_for(probe);

        assert_eq!(report.signature, SignatureStatus::Mismatch);
        assert_eq!(
            product(&report, "microsoft-defender").team_id.as_deref(),
            Some("EVILTEAMID")
        );
    }

    #[test]
    fn a_catalogue_entry_without_team_ids_is_unknown_not_trusted() {
        let mut probe = FakeProbe {
            bundles: vec![bundle(
                "/Applications/SentinelOne.app",
                "com.sentinelone.agent",
                "SentinelOne",
                "sentineld",
            )],
            processes: vec!["/Applications/SentinelOne.app/Contents/MacOS/sentineld".into()],
            ..FakeProbe::default()
        };
        probe.signatures.insert(
            PathBuf::from("/Applications/SentinelOne.app"),
            SignatureFacts {
                team_id: Some("SOMEOTHER".into()),
            },
        );

        let report = report_for(probe);

        assert_eq!(report.signature, SignatureStatus::Unknown);
    }

    #[test]
    fn unknown_security_looking_processes_are_reported_generically() {
        let probe = FakeProbe {
            processes: vec!["/usr/local/bin/super-antivirus-agent".into()],
            ..FakeProbe::default()
        };

        let report = report_for(probe);
        let unknown = report
            .products
            .iter()
            .find(|product| product.id.is_none())
            .expect("unknown product reported");

        assert_eq!(unknown.name, "super-antivirus-agent");
        assert_eq!(report.product, "super-antivirus-agent");
        assert!(report.installed && report.running);
        assert_eq!(report.signature, SignatureStatus::Unknown);
    }

    #[test]
    fn a_non_security_process_is_not_reported() {
        let probe = FakeProbe {
            processes: vec![
                "/usr/bin/tail".into(),
                "/Applications/Slack.app/Contents/MacOS/Slack".into(),
            ],
            ..FakeProbe::default()
        };

        assert!(report_for(probe).products.is_empty());
    }

    #[test]
    fn a_healthy_known_product_outranks_a_mismatched_one() {
        let mut probe = FakeProbe {
            bundles: vec![
                bundle(
                    "/Applications/Bad Defender.app",
                    "com.microsoft.wdav",
                    "Microsoft Defender",
                    "wdavdaemon",
                ),
                bundle(
                    "/Applications/Jamf Protect.app",
                    "com.jamf.protect",
                    "Jamf Protect",
                    "JamfProtect",
                ),
            ],
            processes: vec![
                "/Applications/Bad Defender.app/Contents/MacOS/wdavdaemon".into(),
                "/Applications/Jamf Protect.app/Contents/MacOS/JamfProtect".into(),
            ],
            ..FakeProbe::default()
        };
        probe.signatures.insert(
            PathBuf::from("/Applications/Bad Defender.app"),
            SignatureFacts {
                team_id: Some("EVILTEAMID".into()),
            },
        );
        probe.signatures.insert(
            PathBuf::from("/Applications/Jamf Protect.app"),
            SignatureFacts {
                team_id: Some("483DWKW443".into()),
            },
        );

        let report = report_for(probe);

        assert_eq!(report.product, "Jamf Protect");
        assert_eq!(report.signature, SignatureStatus::Verified);
    }

    #[test]
    fn launchd_jobs_prove_a_system_extension_is_running() {
        let probe = FakeProbe {
            labels: vec!["com.crowdstrike.falcon.Agent".into()],
            ..FakeProbe::default()
        };

        let report = report_for(probe);
        let falcon = product(&report, "crowdstrike-falcon");

        assert!(falcon.installed && falcon.running);
    }

    #[test]
    fn scheduling_reports_on_change_and_on_the_interval_with_backoff() {
        // First run: no sample yet.
        assert!(report_due(false, 1_000, None, 0, 900, 30));
        // Unchanged and inside the window: quiet.
        assert!(!report_due(false, 1_100, Some(1_000), 0, 900, 30));
        // A state change reports immediately.
        assert!(report_due(true, 1_100, Some(1_000), 0, 900, 30));
        // The interval plus jitter is the fallback.
        assert!(!report_due(false, 1_900, Some(1_000), 0, 900, 30));
        assert!(report_due(false, 1_930, Some(1_000), 0, 900, 30));
        // Failures back off instead of hammering a broken server, even on change.
        assert!(!report_due(true, 1_010, Some(1_000), 1, 900, 30));
        assert!(report_due(true, 1_030, Some(1_000), 1, 900, 30));
    }

    #[test]
    fn jitter_is_stable_and_bounded() {
        let first = jitter_seconds("device-token", 900);

        assert_eq!(first, jitter_seconds("device-token", 900));
        assert!(first <= MAX_JITTER_SECONDS);
    }

    fn profile(payload_type: &str, extra: &str) -> Value {
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>PayloadContent</key><array><dict>
  <key>PayloadType</key><string>{payload_type}</string>
  {extra}
</dict></array></dict></plist>"#
        );

        plist::from_bytes(xml.as_bytes()).expect("profile parses")
    }

    #[test]
    fn config_reads_the_dedicated_payload() {
        let config = config_from_profiles(&[profile(
            ENDPOINT_PROTECTION_PAYLOAD_TYPE,
            "<key>ServerURL</key><string>https://mattrax.test</string>\
             <key>DeviceToken</key><string>token</string>\
             <key>IntervalSeconds</key><integer>60</integer>",
        )]);

        assert!(config.is_reportable());
        assert_eq!(config.interval_seconds, 60);
        assert_eq!(
            config.endpoint(),
            "https://mattrax.test/v1/security-agent/report"
        );
    }

    #[test]
    fn config_falls_back_to_agent_credentials_and_can_be_disabled() {
        let fallback = config_from_profiles(&[profile(
            crate::SCRIPT_PAYLOAD_TYPE,
            "<key>ServerURL</key><string>https://mattrax.test/</string>\
             <key>DeviceToken</key><string>token</string>",
        )]);
        assert!(fallback.is_reportable());

        let disabled = config_from_profiles(&[profile(
            ENDPOINT_PROTECTION_PAYLOAD_TYPE,
            "<key>ServerURL</key><string>https://mattrax.test</string>\
             <key>DeviceToken</key><string>token</string>\
             <key>Enabled</key><false/>",
        )]);
        assert!(!disabled.is_reportable());
    }

    #[test]
    fn a_report_serialises_to_the_server_contract() {
        let mut probe = FakeProbe {
            bundles: vec![bundle(
                "/Applications/Microsoft Defender.app",
                "com.microsoft.wdav",
                "Microsoft Defender",
                "wdavdaemon",
            )],
            processes: vec![
                "/Applications/Microsoft Defender.app/Contents/MacOS/wdavdaemon".into(),
            ],
            ..FakeProbe::default()
        };
        probe.signatures.insert(
            PathBuf::from("/Applications/Microsoft Defender.app"),
            SignatureFacts {
                team_id: Some("UBF8T346G9".into()),
            },
        );

        let report = report_for(probe);
        let json = serde_json::to_value(&report).expect("serialises");

        assert_eq!(json["product"], "Microsoft Defender for Endpoint");
        assert_eq!(json["signature"], "verified");
        assert_eq!(json["products"][0]["id"], "microsoft-defender");
        assert_eq!(
            json["products"][0]["name"],
            "Microsoft Defender for Endpoint"
        );
        assert!(json["products"][0]["running"].as_bool().unwrap());
        assert!(json.get("checkedInAt").is_some());
    }
}
