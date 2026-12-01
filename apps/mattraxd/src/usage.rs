//! macOS foreground-application usage sampler.
//!
//! Mattrax records installed applications from MDM inventory but has no way to
//! tell an unused title from one that is used every day. This module samples
//! the frontmost application, accumulates active seconds per bundle id per UTC
//! day, and reports the completed day to the signed agent endpoint
//! (POST <ServerURL>/v1/application-usage-agent/report).
//!
//! Privacy and safety rules:
//!
//! - Only an application bundle id and its display name are ever reported.
//!   Window titles, document names, URLs and per-session samples are never
//!   collected.
//! - A bundle id is sampled only when it is on the whitelist: either the
//!   identifiers delivered in a com.mattrax.application-usage profile, or
//!   (when that payload is absent) the app bundles installed in the standard
//!   application roots. Helper processes, background agents and loginwindow
//!   are therefore never reported.
//! - Sampling pauses while the screen is asleep or the session is idle. The
//!   server's tenant-level opt-out is authoritative; the agent additionally
//!   honours an Enabled=false payload and the MATTRAX_APPLICATION_USAGE=off
//!   environment variable for local testing and self-hosted control.
//! - Elapsed time comes from a monotonic clock and is capped per sample, so a
//!   wall-clock change or a suspended machine cannot fabricate usage. Day
//!   rollover uses the UTC calendar day the ingestion contract requires.
//!
//! The macOS sampler is a small hand-written NSWorkspace binding rather than a
//! new dependency, matching this crate's "no frameworks beyond libc" rule. On
//! any other platform LiveForegroundSampler returns no application, so the
//! daemon builds and runs but reports nothing.

use crate::logging::Logger;
use crate::state;
use chrono::{DateTime, Utc};
use plist::Value;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The profile payload a tenant can use to narrow or disable sampling.
pub const USAGE_PAYLOAD_TYPE: &str = "com.mattrax.application-usage";

pub const SAMPLE_INTERVAL_SECONDS: f64 = 15.0;
pub const DEFAULT_IDLE_AFTER_SECONDS: f64 = 300.0;
pub const MAX_SAMPLE_SECONDS: f64 = 60.0;
pub const MIN_SAMPLE_SECONDS: f64 = 5.0;
/// An application cannot be active for longer than a day.
pub const MAX_ACTIVE_SECONDS_PER_APP: f64 = 86_400.0;
/// The ingestion endpoint accepts at most 500 applications per report.
pub const REPORT_MAX_APPS: usize = 500;
/// Upper bound on in-memory day entries. Real fleets are well below this.
pub const MAX_TRACKED_APPS: usize = 500;
/// Upper bound on completed days awaiting delivery.
pub const MAX_PENDING_DAYS: usize = 7;
pub const MAX_WHITELIST_IDS: usize = 5_000;
const DETAIL_LIMIT: usize = 500;
const CONNECT_TIMEOUT_SECONDS: u64 = 5;
const TOTAL_TIMEOUT_SECONDS: u64 = 20;
const RETRY_BASE_SECONDS: u64 = 5;
const RETRY_MAX_SECONDS: u64 = 900;
const WORKER_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long the device stops observing after a disabled response before it
/// probes again, so a tenant that re-enables collection recovers without a
/// device restart.
const DISABLED_RETRY_SECONDS: i64 = 24 * 60 * 60;
/// Re-read profiles and rescan the installed applications at most this often.
const CONFIG_REFRESH: Duration = Duration::from_secs(6 * 60 * 60);
/// When credentials are missing, check again sooner so a freshly assigned
/// script profile starts usage reporting without waiting six hours.
const CONFIG_RETRY: Duration = Duration::from_secs(5 * 60);

/// One foreground application observed by the sampler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundApp {
    pub bundle_id: String,
    pub name: Option<String>,
}

/// A source of foreground-application samples. Tests inject a recorder.
pub trait ForegroundSampler: Send + Sync {
    /// The frontmost application, or None when there is no session, the
    /// screen is asleep or the platform has no sampler.
    fn foreground(&self) -> Option<ForegroundApp>;

    /// False while the screen is asleep or the user has been idle longer than
    /// idle_after_seconds. Platforms without a detector return true.
    fn session_active(&self, idle_after_seconds: f64) -> bool;
}

/// One application's aggregate for one UTC day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageEntry {
    pub application_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub active_seconds: f64,
}

/// A completed day waiting for delivery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingUsageReport {
    pub day: String,
    pub entries: Vec<UsageEntry>,
    pub server_url: String,
    pub device_token: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub next_attempt_at: i64,
}

/// Persistent sampler state. Loaded from a private, atomically written JSON
/// file; the whole file is bounded by the tracked-application and pending-day
/// caps so a long-running daemon cannot grow without limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageState {
    pub version: u32,
    /// Current UTC day, YYYY-MM-DD.
    pub day: String,
    /// Current day's aggregates keyed by lower-cased bundle id.
    pub entries: BTreeMap<String, UsageEntry>,
    pub pending: VecDeque<PendingUsageReport>,
    /// Unix seconds before which the server has told us the tenant opted out.
    #[serde(default)]
    pub disabled_until: i64,
}

impl Default for UsageState {
    fn default() -> Self {
        Self {
            version: 1,
            day: String::new(),
            entries: BTreeMap::new(),
            pending: VecDeque::new(),
            disabled_until: 0,
        }
    }
}

impl UsageState {
    fn normalised(mut self) -> Self {
        self.version = 1;

        if self.entries.len() > MAX_TRACKED_APPS {
            let mut entries: Vec<_> = self.entries.into_iter().collect();
            entries.sort_by(|left, right| {
                right
                    .1
                    .active_seconds
                    .total_cmp(&left.1.active_seconds)
                    .then_with(|| left.0.cmp(&right.0))
            });
            entries.truncate(MAX_TRACKED_APPS);
            self.entries = entries.into_iter().collect();
        }

        while self.pending.len() > MAX_PENDING_DAYS {
            self.pending.pop_front();
        }

        for report in &mut self.pending {
            report.entries.retain(|entry| entry.active_seconds > 0.0);
            report.entries.sort_by(|left, right| {
                right
                    .active_seconds
                    .total_cmp(&left.active_seconds)
                    .then_with(|| left.application_id.cmp(&right.application_id))
            });
            report.entries.truncate(REPORT_MAX_APPS);
        }

        self
    }
}

/// The sampler's resolved configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageConfig {
    pub enabled: bool,
    pub server_url: String,
    pub device_token: String,
    /// An explicit tenant whitelist. None means "installed app bundles".
    pub bundle_ids: Option<BTreeSet<String>>,
    pub sample_interval_seconds: f64,
    pub idle_after_seconds: f64,
    pub max_sample_seconds: f64,
}

impl Default for UsageConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            server_url: String::new(),
            device_token: String::new(),
            bundle_ids: None,
            sample_interval_seconds: SAMPLE_INTERVAL_SECONDS,
            idle_after_seconds: DEFAULT_IDLE_AFTER_SECONDS,
            max_sample_seconds: MAX_SAMPLE_SECONDS,
        }
    }
}

impl UsageConfig {
    /// Sampling and delivery both need the tenant's agent credentials.
    pub fn reporting(&self) -> bool {
        self.enabled && !self.server_url.trim().is_empty() && !self.device_token.trim().is_empty()
    }

    fn normalised(mut self) -> Self {
        self.sample_interval_seconds =
            finite_or(self.sample_interval_seconds, SAMPLE_INTERVAL_SECONDS)
                .clamp(MIN_SAMPLE_SECONDS, 60.0);
        self.idle_after_seconds =
            finite_or(self.idle_after_seconds, DEFAULT_IDLE_AFTER_SECONDS).max(30.0);
        self.max_sample_seconds = finite_or(self.max_sample_seconds, MAX_SAMPLE_SECONDS)
            .max(self.sample_interval_seconds)
            .min(300.0);
        self.server_url = self.server_url.trim().trim_end_matches('/').to_owned();
        self.bundle_ids = self.bundle_ids.map(|ids| {
            ids.into_iter()
                .map(|id| id.trim().to_ascii_lowercase())
                .filter(|id| valid_bundle_identifier(id))
                .take(MAX_WHITELIST_IDS)
                .collect()
        });
        self
    }
}

/// A bundle id the sampler is allowed to report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Whitelist {
    ids: BTreeSet<String>,
}

impl Whitelist {
    pub fn from_ids(ids: impl IntoIterator<Item = String>) -> Self {
        Self {
            ids: ids
                .into_iter()
                .map(|id| id.trim().to_ascii_lowercase())
                .filter(|id| valid_bundle_identifier(id))
                .take(MAX_WHITELIST_IDS)
                .collect(),
        }
    }

    pub fn allows(&self, bundle_id: &str) -> bool {
        valid_bundle_identifier(bundle_id) && self.ids.contains(&bundle_id.to_ascii_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Build the fallback whitelist from installed .app bundles. Only the
    /// standard application roots are inspected, and the result is capped.
    pub fn installed() -> Self {
        Self::from_ids(installed_bundle_ids())
    }
}

/// A bundle id is well formed when it is a dotted reverse-DNS identifier.
/// This rejects helper labels, spaces, control characters and oversize values
/// before they can reach the server.
pub fn valid_bundle_identifier(value: &str) -> bool {
    if value.is_empty() || value.len() > 255 || !value.contains('.') {
        return false;
    }

    value.split('.').all(|part| {
        !part.is_empty()
            && part.chars().all(|character| {
                character.is_ascii_alphanumeric() || character == '-' || character == '_'
            })
    })
}

fn installed_bundle_ids() -> Vec<String> {
    #[cfg(any(target_os = "macos", test))]
    {
        let mut roots = crate::restricted::deletion_roots();
        let system = PathBuf::from("/System/Applications");

        if !roots.contains(&system) {
            roots.push(system);
        }

        crate::restricted::bundle_snapshot(&roots)
            .into_iter()
            .map(|bundle| bundle.identifier)
            .collect()
    }

    #[cfg(all(not(target_os = "macos"), not(test)))]
    {
        Vec::new()
    }
}

/// Parse one com.mattrax.application-usage payload and fall back to the agent
/// credentials in a script or restricted-software profile.
pub fn usage_config_from_profiles(profiles: &[Value]) -> UsageConfig {
    let mut config = UsageConfig::default();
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
                Some(USAGE_PAYLOAD_TYPE) => {
                    saw_payload = true;
                    config.enabled = boolean(payload, "Enabled").unwrap_or(true);
                    config.server_url = string(payload, "ServerURL").unwrap_or_default().to_owned();
                    config.device_token = string(payload, "DeviceToken")
                        .unwrap_or_default()
                        .to_owned();
                    config.sample_interval_seconds =
                        number(payload, "SampleIntervalSeconds").unwrap_or(SAMPLE_INTERVAL_SECONDS);
                    config.idle_after_seconds =
                        number(payload, "IdleAfterSeconds").unwrap_or(DEFAULT_IDLE_AFTER_SECONDS);
                    config.max_sample_seconds =
                        number(payload, "MaxSampleSeconds").unwrap_or(MAX_SAMPLE_SECONDS);
                    config.bundle_ids = payload
                        .as_dictionary()
                        .and_then(|dictionary| dictionary.get("BundleIdentifiers"))
                        .and_then(Value::as_array)
                        .map(|ids| {
                            ids.iter()
                                .filter_map(Value::as_string)
                                .map(str::to_owned)
                                .collect::<BTreeSet<_>>()
                        });
                }
                Some(crate::SCRIPT_PAYLOAD_TYPE)
                | Some(crate::RESTRICTED_SOFTWARE_PAYLOAD_TYPE)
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

    config.normalised()
}

/// Local opt-out, applied after the profile. The server remains authoritative
/// for the tenant setting: a disabled tenant accepts and discards reports.
pub fn env_opt_out(value: Option<&str>) -> bool {
    matches!(
        value.map(|value| value.trim().to_ascii_lowercase()),
        Some(ref value) if matches!(value.as_str(), "0" | "off" | "false" | "disabled" | "no")
    )
}

/// The current UTC day in the ingestion contract's YYYY-MM-DD form.
pub fn utc_day(now: DateTime<Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

/// Seconds between two monotonic samples, capped. Never negative.
pub fn elapsed_seconds(last: Instant, now: Instant, cap: f64) -> f64 {
    now.saturating_duration_since(last)
        .as_secs_f64()
        .max(0.0)
        .min(cap)
}

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

fn cap_detail(value: String) -> String {
    value.chars().take(DETAIL_LIMIT).collect()
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .as_dictionary()
        .and_then(|dictionary| dictionary.get(key))
        .and_then(Value::as_string)
}

fn boolean(value: &Value, key: &str) -> Option<bool> {
    value
        .as_dictionary()
        .and_then(|dictionary| dictionary.get(key))
        .and_then(Value::as_boolean)
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value
        .as_dictionary()
        .and_then(|dictionary| dictionary.get(key))
        .and_then(|value| {
            value
                .as_signed_integer()
                .map(|number| number as f64)
                .or_else(|| value.as_real())
        })
}

/// A small, bounded accumulator around a persisted UsageState.
///
/// The tracker is deliberately independent of threads and the macOS API so the
/// accumulation, rollover and retry rules can be tested on any host.
#[derive(Debug)]
pub struct UsageTracker {
    pub state: UsageState,
    pub config: UsageConfig,
    pub whitelist: Whitelist,
    last_sample: Option<(Instant, String)>,
    last_attempt: Option<Instant>,
}

impl UsageTracker {
    pub fn new(state: UsageState, config: UsageConfig, whitelist: Whitelist) -> Self {
        Self {
            state: state.normalised(),
            config,
            whitelist,
            last_sample: None,
            last_attempt: None,
        }
    }

    pub fn set_whitelist(&mut self, whitelist: Whitelist) {
        self.whitelist = whitelist;
    }

    /// True when a sample is due. Active and paused ticks both count, so a
    /// paused session does not rebuild a large delta when it resumes.
    pub fn sample_due(&mut self, now: Instant) -> bool {
        let due = self
            .last_attempt
            .map(|last| {
                now.saturating_duration_since(last).as_secs_f64()
                    >= self.config.sample_interval_seconds
            })
            .unwrap_or(true);

        if due {
            self.last_attempt = Some(now);
        }

        due
    }

    /// Forget the previous sample so the first active sample after a pause
    /// contributes no time.
    pub fn pause(&mut self) {
        self.last_sample = None;
    }

    /// Record the current frontmost app. Returns the seconds added.
    pub fn observe(&mut self, app: &ForegroundApp, now: Instant, day: &str) -> f64 {
        if !self.config.reporting() || !self.whitelist.allows(&app.bundle_id) {
            self.last_sample = None;
            return 0.0;
        }

        let Some((last, last_day)) = self.last_sample.clone() else {
            self.last_sample = Some((now, day.to_owned()));
            return 0.0;
        };

        let seconds = if last_day == day {
            elapsed_seconds(last, now, self.config.max_sample_seconds)
        } else {
            0.0
        };

        self.last_sample = Some((now, day.to_owned()));

        if seconds <= 0.0 {
            return 0.0;
        }

        self.record(&app.bundle_id, app.name.as_deref(), seconds, day);

        seconds
    }

    /// Add seconds to one application, enforcing the per-app and per-day caps.
    pub fn record(&mut self, bundle_id: &str, name: Option<&str>, seconds: f64, day: &str) {
        if !self.whitelist.allows(bundle_id) || seconds <= 0.0 || seconds.is_nan() {
            return;
        }

        self.roll_to(day);

        let key = bundle_id.to_ascii_lowercase();
        let safe_name = name.map(sanitise_name).filter(|name| !name.is_empty());
        let seconds = seconds.min(MAX_ACTIVE_SECONDS_PER_APP);

        if let Some(entry) = self.state.entries.get_mut(&key) {
            entry.active_seconds = (entry.active_seconds + seconds).min(MAX_ACTIVE_SECONDS_PER_APP);
            entry.name = entry.name.take().or(safe_name);
            return;
        }

        if self.state.entries.len() >= MAX_TRACKED_APPS {
            let (smallest_key, smallest_seconds) = self
                .state
                .entries
                .iter()
                .min_by(|left, right| left.1.active_seconds.total_cmp(&right.1.active_seconds))
                .map(|(key, entry)| (key.clone(), entry.active_seconds))
                .unwrap_or_default();

            if seconds <= smallest_seconds {
                return;
            }

            self.state.entries.remove(&smallest_key);
        }

        self.state.entries.insert(
            key,
            UsageEntry {
                application_id: bundle_id.to_owned(),
                name: safe_name,
                active_seconds: seconds,
            },
        );
    }

    /// Move the current day to the pending queue when the calendar day changes.
    /// A backwards clock merges into an existing pending day instead of
    /// discarding or double-reporting it.
    pub fn roll_to(&mut self, day: &str) {
        if self.state.day == day {
            return;
        }

        if !self.state.day.is_empty() && !self.state.entries.is_empty() {
            let entries = self.report_entries();

            if self.config.reporting() && !entries.is_empty() {
                let previous = self.state.day.clone();
                self.queue_report(&previous, entries);
            }
        }

        self.state.day = day.to_owned();
        self.state.entries.clear();
    }

    fn queue_report(&mut self, day: &str, entries: Vec<UsageEntry>) {
        if let Some(existing) = self
            .state
            .pending
            .iter_mut()
            .find(|report| report.day == day)
        {
            merge_entries(&mut existing.entries, entries);
            existing.entries.truncate(REPORT_MAX_APPS);
            existing.next_attempt_at = 0;
            return;
        }

        while self.state.pending.len() >= MAX_PENDING_DAYS {
            self.state.pending.pop_front();
        }

        self.state.pending.push_back(PendingUsageReport {
            day: day.to_owned(),
            entries,
            server_url: self.config.server_url.clone(),
            device_token: self.config.device_token.clone(),
            attempts: 0,
            next_attempt_at: 0,
        });
    }

    /// The current day's entries in report order.
    pub fn report_entries(&self) -> Vec<UsageEntry> {
        let mut entries: Vec<_> = self.state.entries.values().cloned().collect();

        entries.retain(|entry| entry.active_seconds > 0.0);
        entries.sort_by(|left, right| {
            right
                .active_seconds
                .total_cmp(&left.active_seconds)
                .then_with(|| left.application_id.cmp(&right.application_id))
        });
        entries.truncate(REPORT_MAX_APPS);

        for entry in &mut entries {
            entry.active_seconds = entry.active_seconds.min(MAX_ACTIVE_SECONDS_PER_APP).round();
        }

        entries
    }

    /// Persist the current day even when it is empty, so a restart keeps the
    /// day boundary and does not attribute the gap to a new day.
    pub fn persist(&self, path: &Path) -> std::io::Result<()> {
        state::save_json(path, &self.state)
    }

    /// The next pending report that is due, without removing it.
    pub fn due_report(&mut self, now: i64, day: &str) -> Option<PendingUsageReport> {
        self.roll_to(day);

        self.state
            .pending
            .iter()
            .find(|report| report.next_attempt_at <= now)
            .cloned()
    }

    pub fn complete(&mut self, day: &str) {
        self.state.pending.retain(|report| report.day != day);
    }

    /// True while the server has told us this tenant opted out. The agent then
    /// stops observing and drops queued days instead of continuing to send
    /// telemetry a tenant has disabled.
    pub fn disabled(&self, now: i64) -> bool {
        self.state.disabled_until > now
    }

    /// Pause after a disabled response. Sampling resumes after the window so a
    /// tenant that re-enables collection does not need a device restart.
    pub fn disable(&mut self, now: i64, seconds: i64) {
        self.state.disabled_until = now.saturating_add(seconds);
        self.discard_all();
    }

    /// Drop every observation and queued day without sending it. Used for a
    /// local opt-out (profile or environment): a queued day must not be posted
    /// after the device has been told to stop collecting.
    pub fn discard_all(&mut self) {
        self.state.pending.clear();
        self.state.entries.clear();
        self.state.day.clear();
        self.last_sample = None;
    }

    pub fn fail(&mut self, day: &str, now: i64, error: &str) -> u64 {
        let Some(report) = self
            .state
            .pending
            .iter_mut()
            .find(|report| report.day == day)
        else {
            return RETRY_BASE_SECONDS;
        };

        report.attempts = report.attempts.saturating_add(1);
        let delay = retry_delay_seconds(report.attempts);
        report.next_attempt_at = now.saturating_add(delay as i64);
        let _ = error;

        delay
    }
}

fn sanitise_name(name: &str) -> String {
    name.chars()
        .filter(|character| !character.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(128)
        .collect()
}

fn merge_entries(target: &mut Vec<UsageEntry>, incoming: Vec<UsageEntry>) {
    for entry in incoming {
        if let Some(existing) = target.iter_mut().find(|existing| {
            existing
                .application_id
                .eq_ignore_ascii_case(&entry.application_id)
        }) {
            existing.active_seconds =
                (existing.active_seconds + entry.active_seconds).min(MAX_ACTIVE_SECONDS_PER_APP);
            existing.name = existing.name.take().or(entry.name);
        } else {
            target.push(entry);
        }
    }

    target.sort_by(|left, right| {
        right
            .active_seconds
            .total_cmp(&left.active_seconds)
            .then_with(|| left.application_id.cmp(&right.application_id))
    });
}

/// One sample emitted by the console-session helper.
///
/// The daemon runs as a launchd system daemon, which on macOS does not share
/// the logged-in user's WindowServer session; NSWorkspace can legitimately
/// return no frontmost application there. When that happens the daemon asks a
/// one-shot copy of itself, started with launchctl asuser <uid>, for a sample.
/// The helper also re-checks idle/screen state because the system context's
/// CoreGraphics view is not the user's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleSample {
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl ConsoleSample {
    pub fn foreground(&self) -> Option<ForegroundApp> {
        if !self.active {
            return None;
        }

        Some(ForegroundApp {
            bundle_id: self.bundle_id.clone()?,
            name: self.name.clone(),
        })
    }
}

/// Sample the current session. Runs inside the helper, so NSWorkspace is in the
/// user's launchd domain.
pub fn current_sample(idle_after_seconds: f64) -> ConsoleSample {
    let sampler = LiveForegroundSampler;

    if !sampler.session_active(idle_after_seconds) {
        return ConsoleSample {
            active: false,
            bundle_id: None,
            name: None,
        };
    }

    match sampler.foreground() {
        Some(app) => ConsoleSample {
            active: true,
            bundle_id: Some(app.bundle_id),
            name: app.name,
        },
        None => ConsoleSample {
            active: true,
            bundle_id: None,
            name: None,
        },
    }
}

/// The hidden command's output. One compact JSON object per invocation; the
/// daemon treats anything else as no sample.
pub fn print_current_sample() {
    let sample = current_sample(DEFAULT_IDLE_AFTER_SECONDS);

    if let Ok(json) = serde_json::to_string(&sample) {
        println!("{json}");
    }
}

pub fn parse_console_sample(output: &[u8]) -> Option<ConsoleSample> {
    serde_json::from_slice(output.trim_ascii()).ok()
}

/// Arguments for the console-session helper. Shared with tests so the launchd
/// contract is asserted without spawning a process.
pub fn console_sample_arguments(uid: u32, executable: &Path) -> Vec<String> {
    vec![
        "asuser".into(),
        uid.to_string(),
        executable.to_string_lossy().into_owned(),
        "agent".into(),
        "usage-sample".into(),
    ]
}

/// Ask the console user's launchd domain for one sample. This is a fallback:
/// it is only called when the daemon's own NSWorkspace lookup returns nothing.
/// A one-second deadline keeps a wedged helper from stalling sampling.
pub fn sample_in_console_session(uid: u32) -> Option<ConsoleSample> {
    let executable = std::env::current_exe().ok()?;
    let arguments = console_sample_arguments(uid, &executable);
    let mut command = Command::new("/bin/launchctl");
    command
        .args(&arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(1);

    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let output = child.wait_with_output().ok()?;

                return parse_console_sample(&output.stdout);
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();

                return None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
}

pub fn retry_delay_seconds(attempts: u32) -> u64 {
    let exponent = attempts.saturating_sub(1).min(16);

    RETRY_BASE_SECONDS
        .saturating_mul(1_u64 << exponent)
        .min(RETRY_MAX_SECONDS)
}

pub fn endpoint_for(server_url: &str) -> String {
    format!(
        "{}/v1/application-usage-agent/report",
        server_url.trim_matches('/')
    )
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageReportBody<'a> {
    day: &'a str,
    apps: Vec<UsageReportApp>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageReportApp {
    application_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    active_seconds: i64,
}

/// Send one completed day. Injectable so retry tests never touch the network.
/// What the server did with a report. A disabled tenant is not an error: the
/// device must stop observing instead of retrying the same data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageDelivery {
    Stored,
    Disabled,
}

#[derive(Debug, Default, Deserialize)]
struct UsageReportResponse {
    #[serde(default)]
    disabled: bool,
}

pub trait UsageReporter: Send + Sync {
    fn send(&self, report: &PendingUsageReport) -> Result<UsageDelivery, String>;
}

pub struct CurlUsageReporter;

impl UsageReporter for CurlUsageReporter {
    fn send(&self, report: &PendingUsageReport) -> Result<UsageDelivery, String> {
        let body = UsageReportBody {
            day: &report.day,
            apps: report
                .entries
                .iter()
                .take(REPORT_MAX_APPS)
                .map(|entry| UsageReportApp {
                    application_id: entry.application_id.clone(),
                    name: entry.name.clone(),
                    active_seconds: entry
                        .active_seconds
                        .clamp(0.0, MAX_ACTIVE_SECONDS_PER_APP)
                        .round() as i64,
                })
                .collect(),
        };

        if body.apps.is_empty() {
            return Ok(UsageDelivery::Stored);
        }

        let data = serde_json::to_vec(&body)
            .map_err(|error| format!("could not encode report: {error}"))?;
        let arguments = curl_arguments(&report.server_url, &report.device_token);
        let mut child = Command::new(curl())
            .args(&arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("could not start curl: {error}"))?;

        let write_result = child
            .stdin
            .take()
            .map(|mut stdin| stdin.write_all(&data))
            .transpose();
        let output = child
            .wait_with_output()
            .map_err(|error| format!("could not wait for curl: {error}"))?;

        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);

            return Err(format!(
                "curl exited {}: {}",
                output.status.code().unwrap_or(-1),
                cap_detail(detail.trim().to_owned())
            ));
        }

        write_result.map_err(|error| format!("could not send report: {error}"))?;

        let response: UsageReportResponse =
            serde_json::from_slice(&output.stdout).unwrap_or_default();

        Ok(if response.disabled {
            UsageDelivery::Disabled
        } else {
            UsageDelivery::Stored
        })
    }
}

fn curl_arguments(server_url: &str, device_token: &str) -> Vec<String> {
    [
        "--fail",
        "--silent",
        "--show-error",
        "--connect-timeout",
        &CONNECT_TIMEOUT_SECONDS.to_string(),
        "--max-time",
        &TOTAL_TIMEOUT_SECONDS.to_string(),
        "-X",
        "POST",
        "-H",
        "content-type: application/json",
        "-H",
        &format!("authorization: Bearer {device_token}"),
        "--data-binary",
        "@-",
        &endpoint_for(server_url),
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[cfg(target_os = "macos")]
fn curl() -> &'static str {
    "/usr/bin/curl"
}

#[cfg(not(target_os = "macos"))]
fn curl() -> &'static str {
    "curl"
}

/// The live sampler. Only macOS can report a frontmost application; every
/// other platform returns None so the daemon still runs without telemetry.
pub struct LiveForegroundSampler;

impl ForegroundSampler for LiveForegroundSampler {
    fn foreground(&self) -> Option<ForegroundApp> {
        #[cfg(target_os = "macos")]
        {
            macos::foreground()
        }

        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn session_active(&self, idle_after_seconds: f64) -> bool {
        #[cfg(target_os = "macos")]
        {
            macos::session_active(idle_after_seconds)
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = idle_after_seconds;
            false
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::ForegroundApp;
    use std::ffi::{c_char, c_void, CStr};

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayIsAsleep(display: u32) -> i32;
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *const c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    type SendObject = unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void;
    type SendCString = unsafe extern "C" fn(*mut c_void, *const c_void) -> *const c_char;

    /// kCGEventSourceStateCombinedSessionState, the state that covers input
    /// from any device in the login session.
    const COMBINED_SESSION_STATE: i32 = 0;
    /// kCGAnyInputEventType.
    const ANY_INPUT_EVENT: u32 = u32::MAX;

    fn object_send() -> SendObject {
        // objc_msgSend is a single symbol with no stable Rust signature; the
        // caller chooses the prototype for the selector it sends.
        unsafe { std::mem::transmute(objc_msgSend as *const ()) }
    }

    fn string_send() -> SendCString {
        unsafe { std::mem::transmute(objc_msgSend as *const ()) }
    }

    unsafe fn send(object: *mut c_void, selector: &CStr) -> *mut c_void {
        object_send()(object, sel_registerName(selector.as_ptr()))
    }

    unsafe fn send_string(object: *mut c_void, selector: &CStr) -> *const c_char {
        string_send()(object, sel_registerName(selector.as_ptr()))
    }

    unsafe fn utf8(object: *mut c_void) -> Option<String> {
        if object.is_null() {
            return None;
        }

        let value = send_string(object, c"UTF8String");

        if value.is_null() {
            None
        } else {
            Some(CStr::from_ptr(value).to_string_lossy().into_owned())
        }
    }

    pub(super) fn foreground() -> Option<ForegroundApp> {
        unsafe {
            let pool = objc_autoreleasePoolPush();

            let result = (|| {
                let workspace_class = objc_getClass(c"NSWorkspace".as_ptr());

                if workspace_class.is_null() {
                    return None;
                }

                let workspace = send(workspace_class, c"sharedWorkspace");

                if workspace.is_null() {
                    return None;
                }

                let application = send(workspace, c"frontmostApplication");

                if application.is_null() {
                    return None;
                }

                let bundle_id = utf8(send(application, c"bundleIdentifier"))?;
                let name = utf8(send(application, c"localizedName"));

                Some(ForegroundApp { bundle_id, name })
            })();

            objc_autoreleasePoolPop(pool);
            result
        }
    }

    pub(super) fn session_active(idle_after_seconds: f64) -> bool {
        unsafe {
            if CGDisplayIsAsleep(CGMainDisplayID()) != 0 {
                return false;
            }

            let idle =
                CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION_STATE, ANY_INPUT_EVENT);

            // A negative or non-finite value means the API could not tell us;
            // treating that as active avoids silently disabling telemetry.
            !(idle.is_finite() && idle >= 0.0 && idle > idle_after_seconds)
        }
    }
}

/// The usage state file lives beside the daemon state, in the same private
/// directory, and is written with the same atomic private-file helper.
pub fn usage_state_path(state_path: &Path) -> PathBuf {
    state_path.with_file_name("usage-state.json")
}

pub fn load_state(path: &Path) -> UsageState {
    let state: UsageState = state::load_json(path);

    state.normalised()
}

/// Build the tracker from installed profiles and the persisted day file.
pub fn tracker_from_system(state_path: &Path) -> UsageTracker {
    let path = usage_state_path(state_path);
    let profiles = crate::profiles::installed_profile_values();
    let mut config = usage_config_from_profiles(&profiles);
    config.enabled =
        config.enabled && !env_opt_out(std::env::var("MATTRAX_APPLICATION_USAGE").ok().as_deref());

    let whitelist = match &config.bundle_ids {
        Some(ids) => Whitelist::from_ids(ids.iter().cloned()),
        None => Whitelist::installed(),
    };

    UsageTracker::new(load_state(&path), config, whitelist)
}

/// One-shot path for mattraxd agent once: roll the day, persist and attempt
/// every currently due delivery once. It never samples, because a one-shot
/// process has no previous monotonic sample to measure from.
pub fn flush_once(
    tracker: &mut UsageTracker,
    path: &Path,
    reporter: &dyn UsageReporter,
    logger: &Logger,
    now: DateTime<Utc>,
) {
    let day = utc_day(now);
    let now_epoch = unix_timestamp(now);

    if !tracker.config.enabled {
        tracker.discard_all();
        let _ = tracker.persist(path);

        return;
    }

    tracker.roll_to(&day);

    if let Err(error) = tracker.persist(path) {
        logger.log(format!("could not save usage state: {error}"));
    }

    while let Some(report) = tracker.due_report(now_epoch, &day) {
        match reporter.send(&report) {
            Ok(UsageDelivery::Stored) => {
                tracker.complete(&report.day);
                logger.log(format!(
                    "usage report for {} delivered ({} applications)",
                    report.day,
                    report.entries.len()
                ));
            }
            Ok(UsageDelivery::Disabled) => {
                tracker.disable(now_epoch, DISABLED_RETRY_SECONDS);
                logger.log("application usage disabled by the tenant; sampling paused");
                break;
            }
            Err(error) => {
                tracker.fail(&report.day, now_epoch, &error);
                logger.log(format!(
                    "usage report for {} failed; will retry: {error}",
                    report.day
                ));
                break;
            }
        }
    }

    if let Err(error) = tracker.persist(path) {
        logger.log(format!("could not save usage state: {error}"));
    }
}

pub struct UsageWorker {
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for UsageWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start the sampling and delivery worker. It is owned by the daemon loop and
/// stopped when the process exits.
pub fn start_system_worker(state_path: &Path) -> UsageWorker {
    let path = usage_state_path(state_path);
    let state_path = state_path.to_path_buf();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);

    let thread = thread::spawn(move || {
        let logger = Logger::system();
        let initial = tracker_from_system(&state_path);
        let mut next_config_refresh = Instant::now()
            + if initial.config.reporting() {
                CONFIG_REFRESH
            } else {
                CONFIG_RETRY
            };
        let tracker = Arc::new(Mutex::new(initial));
        let sampler = LiveForegroundSampler;
        let reporter = CurlUsageReporter;
        let mut last_persist = Instant::now();

        while !worker_stop.load(Ordering::Acquire) {
            let now = Instant::now();
            let wall = Utc::now();
            let day = utc_day(wall);

            {
                let mut tracker = lock(&tracker);

                if now >= next_config_refresh {
                    let profiles = crate::profiles::installed_profile_values();
                    let mut config = usage_config_from_profiles(&profiles);
                    config.enabled = config.enabled
                        && !env_opt_out(std::env::var("MATTRAX_APPLICATION_USAGE").ok().as_deref());

                    let whitelist = match &config.bundle_ids {
                        Some(ids) => Whitelist::from_ids(ids.iter().cloned()),
                        None => Whitelist::installed(),
                    };

                    let locally_disabled = !config.enabled;

                    tracker.config = config;
                    tracker.set_whitelist(whitelist);

                    if locally_disabled {
                        tracker.discard_all();
                    }

                    next_config_refresh = now
                        + if tracker.config.reporting() {
                            CONFIG_REFRESH
                        } else {
                            CONFIG_RETRY
                        };

                    if !tracker.config.reporting() {
                        logger.log("usage sampling waiting for agent credentials");
                    }
                }

                let day_changed = tracker.state.day != day;
                tracker.roll_to(&day);

                if tracker.sample_due(now) {
                    let active = tracker.config.reporting()
                        && !tracker.disabled(unix_timestamp(wall))
                        && sampler.session_active(tracker.config.idle_after_seconds);

                    if active {
                        match sampler.foreground() {
                            Some(app) => {
                                tracker.observe(&app, now, &day);
                            }
                            None => {
                                // A launchd system daemon may not see the
                                // logged-in WindowServer session. Ask the
                                // console user's domain before giving up.
                                let sample = console_uid()
                                    .and_then(sample_in_console_session)
                                    .and_then(|sample| sample.foreground());

                                if let Some(app) = sample {
                                    tracker.observe(&app, now, &day);
                                } else {
                                    tracker.pause();
                                }
                            }
                        }
                    } else {
                        tracker.pause();
                    }
                }

                if day_changed || now.duration_since(last_persist).as_secs() >= 60 {
                    last_persist = now;

                    if let Err(error) = tracker.persist(&path) {
                        logger.log(format!("could not save usage state: {error}"));
                    }
                }
            }

            // Network work happens outside the tracker lock so a slow endpoint
            // never delays the next sample.
            let due = {
                let mut tracker = lock(&tracker);

                if tracker.config.enabled {
                    tracker.due_report(unix_timestamp(wall), &day)
                } else {
                    None
                }
            };

            if let Some(report) = due {
                let outcome = reporter.send(&report);
                let mut tracker = lock(&tracker);

                match outcome {
                    Ok(UsageDelivery::Stored) => {
                        tracker.complete(&report.day);
                        logger.log(format!(
                            "usage report for {} delivered ({} applications)",
                            report.day,
                            report.entries.len()
                        ));
                    }
                    Ok(UsageDelivery::Disabled) => {
                        tracker.disable(unix_timestamp(wall), DISABLED_RETRY_SECONDS);
                        logger.log("application usage disabled by the tenant; sampling paused");
                    }
                    Err(error) => {
                        let delay = tracker.fail(&report.day, unix_timestamp(wall), &error);
                        logger.log(format!(
                            "usage report for {} failed (attempt {}); retrying in {delay}s: {error}",
                            report.day,
                            report.attempts + 1
                        ));
                    }
                }

                if let Err(error) = tracker.persist(&path) {
                    logger.log(format!("could not save usage state: {error}"));
                }
            }

            thread::sleep(WORKER_POLL_INTERVAL);
        }

        let guard = lock(&tracker);

        if let Err(error) = guard.persist(&path) {
            logger.log(format!("could not save usage state on shutdown: {error}"));
        }
    });

    UsageWorker {
        stop,
        thread: Some(thread),
    }
}

fn console_uid() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        crate::host::console_uid(&crate::host::console_user())
    }

    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn lock(tracker: &Arc<Mutex<UsageTracker>>) -> std::sync::MutexGuard<'_, UsageTracker> {
    tracker
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn unix_timestamp(now: DateTime<Utc>) -> i64 {
    now.timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    fn config() -> UsageConfig {
        UsageConfig {
            server_url: "https://mattrax.test/api/".into(),
            device_token: "device-token".into(),
            ..UsageConfig::default()
        }
    }

    fn whitelist() -> Whitelist {
        Whitelist::from_ids(["com.example.app".into(), "com.apple.Safari".into()])
    }

    fn tracker() -> UsageTracker {
        UsageTracker::new(
            UsageState {
                day: "2026-12-01".into(),
                ..UsageState::default()
            },
            config(),
            whitelist(),
        )
    }

    fn app(id: &str) -> ForegroundApp {
        ForegroundApp {
            bundle_id: id.into(),
            name: Some("Example".into()),
        }
    }

    #[test]
    fn only_well_formed_dotted_bundle_ids_are_accepted() {
        assert!(valid_bundle_identifier("com.example.app"));
        assert!(valid_bundle_identifier("com.apple.Safari"));
        assert!(valid_bundle_identifier("com.example.my-app_2"));

        assert!(!valid_bundle_identifier(""));
        assert!(!valid_bundle_identifier("noseparator"));
        assert!(!valid_bundle_identifier("com..example"));
        assert!(!valid_bundle_identifier("com.example app"));
        assert!(!valid_bundle_identifier("com.example.app\n"));
        assert!(!valid_bundle_identifier(&"a".repeat(256)));
    }

    #[test]
    fn a_whitelist_rejects_unlisted_ids_and_names_are_sanitised() {
        let mut tracker = tracker();
        let first = Instant::now();
        let second = first + Duration::from_secs(30);

        assert_eq!(
            tracker.observe(&app("com.example.app"), first, "2026-12-01"),
            0.0
        );
        assert_eq!(
            tracker.observe(&app("com.example.app"), second, "2026-12-01"),
            30.0
        );

        tracker.record("com.other.app", Some("Other"), 100.0, "2026-12-01");

        assert_eq!(tracker.state.entries.len(), 1);
        assert_eq!(
            tracker.state.entries["com.example.app"].name.as_deref(),
            Some("Example")
        );
    }

    #[test]
    fn a_sample_cannot_exceed_the_cap_or_a_day() {
        let mut tracker = tracker();
        let first = Instant::now();
        let later = first + Duration::from_secs(10 * 60);

        tracker.record("com.example.app", None, 1.0, "2026-12-01");
        assert_eq!(
            tracker.observe(&app("com.example.app"), first, "2026-12-01"),
            0.0
        );
        assert_eq!(
            tracker.observe(&app("com.example.app"), later, "2026-12-01"),
            tracker.config.max_sample_seconds
        );

        tracker.record(
            "com.example.app",
            None,
            MAX_ACTIVE_SECONDS_PER_APP,
            "2026-12-01",
        );
        assert_eq!(
            tracker.state.entries["com.example.app"].active_seconds,
            MAX_ACTIVE_SECONDS_PER_APP
        );
    }

    #[test]
    fn tracked_applications_are_bounded() {
        let ids: Vec<String> = (0..MAX_TRACKED_APPS + 50)
            .map(|index| format!("com.example.app{index}"))
            .collect();
        let mut tracker = UsageTracker::new(
            UsageState {
                day: "2026-12-01".into(),
                ..UsageState::default()
            },
            config(),
            Whitelist::from_ids(ids.clone()),
        );

        for id in &ids {
            tracker.record(id, None, 1.0, "2026-12-01");
        }

        assert_eq!(tracker.state.entries.len(), MAX_TRACKED_APPS);
        assert!(tracker.state.entries.contains_key("com.example.app0"));
    }

    #[test]
    fn day_rollover_queues_the_completed_day_once() {
        let mut tracker = tracker();
        tracker.record("com.example.app", None, 90.0, "2026-12-01");

        tracker.roll_to("2026-12-02");

        assert_eq!(tracker.state.day, "2026-12-02");
        assert!(tracker.state.entries.is_empty());
        assert_eq!(tracker.state.pending.len(), 1);
        assert_eq!(tracker.state.pending[0].day, "2026-12-01");
        assert_eq!(tracker.state.pending[0].entries[0].active_seconds, 90.0);

        // The same rollover is idempotent, and an empty day queues nothing.
        tracker.roll_to("2026-12-02");
        tracker.roll_to("2026-12-03");
        assert_eq!(tracker.state.pending.len(), 1);
    }

    #[test]
    fn a_backwards_clock_merges_into_the_existing_pending_day() {
        let mut tracker = tracker();
        tracker.record("com.example.app", None, 30.0, "2026-12-01");
        tracker.roll_to("2026-12-02");
        tracker.record("com.example.app", None, 45.0, "2026-12-01");

        tracker.roll_to("2026-12-02");

        assert_eq!(tracker.state.pending.len(), 1);
        assert_eq!(tracker.state.pending[0].entries[0].active_seconds, 75.0);
    }

    #[test]
    fn pending_days_are_bounded() {
        let mut tracker = tracker();

        for day in 1..=MAX_PENDING_DAYS + 3 {
            tracker.record("com.example.app", None, 10.0, &format!("2026-12-{day:02}"));
        }

        tracker.roll_to("2026-12-31");

        assert_eq!(tracker.state.pending.len(), MAX_PENDING_DAYS);
        assert_eq!(tracker.state.pending.back().unwrap().day, "2026-12-10");
    }

    #[test]
    fn a_report_orders_by_usage_and_truncates() {
        let ids: Vec<String> = (0..REPORT_MAX_APPS + 20)
            .map(|index| format!("com.example.app{index}"))
            .collect();
        let mut tracker = UsageTracker::new(
            UsageState {
                day: "2026-12-01".into(),
                ..UsageState::default()
            },
            config(),
            Whitelist::from_ids(ids.clone()),
        );

        for (index, id) in ids.iter().enumerate() {
            tracker.record(id, None, index as f64 + 1.0, "2026-12-01");
        }

        let entries = tracker.report_entries();

        assert_eq!(entries.len(), REPORT_MAX_APPS);
        assert_eq!(
            entries[0].application_id,
            format!("com.example.app{}", ids.len() - 1)
        );
    }

    #[test]
    fn reports_round_seconds_before_sending() {
        let mut tracker = tracker();
        tracker.record("com.example.app", None, 12.6, "2026-12-01");

        assert_eq!(tracker.report_entries()[0].active_seconds, 13.0);
    }

    #[test]
    fn retry_backoff_grows_and_caps() {
        assert_eq!(retry_delay_seconds(0), RETRY_BASE_SECONDS);
        assert_eq!(retry_delay_seconds(1), RETRY_BASE_SECONDS);
        assert_eq!(retry_delay_seconds(2), RETRY_BASE_SECONDS * 2);
        assert_eq!(retry_delay_seconds(20), RETRY_MAX_SECONDS);
    }

    #[test]
    fn endpoint_trims_slashes() {
        assert_eq!(
            endpoint_for("https://mattrax.test/api/"),
            "https://mattrax.test/api/v1/application-usage-agent/report"
        );
        assert_eq!(
            endpoint_for("https://mattrax.test///"),
            "https://mattrax.test/v1/application-usage-agent/report"
        );
    }

    #[test]
    fn state_round_trips_and_is_capped_on_load() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("usage-state.json");
        let mut tracker = tracker();
        tracker.record("com.example.app", Some("Example"), 30.0, "2026-12-01");

        tracker.persist(&path).expect("state saves");

        let loaded = load_state(&path);
        assert_eq!(loaded.day, "2026-12-01");
        assert_eq!(loaded.entries["com.example.app"].active_seconds, 30.0);

        let mut oversized = loaded;
        for index in 0..MAX_TRACKED_APPS + 5 {
            oversized.entries.insert(
                format!("com.example.extra{index}"),
                UsageEntry {
                    application_id: format!("com.example.extra{index}"),
                    name: None,
                    active_seconds: index as f64,
                },
            );
        }
        assert_eq!(oversized.normalised().entries.len(), MAX_TRACKED_APPS);
    }

    #[test]
    fn a_payload_overrides_defaults_and_falls_back_to_script_credentials() {
        let profile: Value = plist::from_bytes(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>PayloadContent</key><array>
  <dict>
    <key>PayloadType</key><string>com.mattrax.application-usage</string>
    <key>Enabled</key><false/>
    <key>ServerURL</key><string>https://usage.test/api/</string>
    <key>DeviceToken</key><string>usage-token</string>
    <key>SampleIntervalSeconds</key><integer>30</integer>
    <key>IdleAfterSeconds</key><integer>120</integer>
    <key>MaxSampleSeconds</key><integer>45</integer>
    <key>BundleIdentifiers</key><array><string>com.example.only</string></array>
  </dict>
</array></dict></plist>"#,
        )
        .expect("profile parses");

        let config = usage_config_from_profiles(&[profile]);
        assert!(!config.enabled);
        assert_eq!(config.server_url, "https://usage.test/api");
        assert_eq!(config.device_token, "usage-token");
        assert_eq!(config.sample_interval_seconds, 30.0);
        assert_eq!(config.idle_after_seconds, 120.0);
        assert_eq!(config.max_sample_seconds, 45.0);
        assert_eq!(
            config.bundle_ids.unwrap().into_iter().collect::<Vec<_>>(),
            vec!["com.example.only"]
        );

        let script: Value = plist::from_bytes(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>PayloadContent</key><array>
  <dict>
    <key>PayloadType</key><string>com.mattrax.script</string>
    <key>ScriptID</key><string>s</string>
    <key>Content</key><string>true</string>
    <key>ServerURL</key><string>https://fallback.test/api/</string>
    <key>DeviceToken</key><string>fallback-token</string>
  </dict>
</array></dict></plist>"#,
        )
        .expect("profile parses");

        let fallback = usage_config_from_profiles(&[script]);
        assert!(fallback.enabled);
        assert_eq!(fallback.server_url, "https://fallback.test/api");
        assert_eq!(fallback.device_token, "fallback-token");
    }

    #[test]
    fn env_opt_out_accepts_only_falsey_values() {
        for value in ["0", "off", "FALSE", "disabled", "no", " off "] {
            assert!(env_opt_out(Some(value)), "{value} should opt out");
        }

        for value in ["1", "on", "true", "", "anything"] {
            assert!(!env_opt_out(Some(value)), "{value} should stay enabled");
        }

        assert!(!env_opt_out(None));
    }

    #[derive(Default)]
    struct RecordingReporter {
        calls: AtomicUsize,
        outcome: Mutex<VecDeque<Result<UsageDelivery, String>>>,
    }

    impl UsageReporter for RecordingReporter {
        fn send(&self, _report: &PendingUsageReport) -> Result<UsageDelivery, String> {
            self.calls.fetch_add(1, AtomicOrdering::SeqCst);

            self.outcome
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(UsageDelivery::Stored))
        }
    }

    #[test]
    fn a_successful_report_is_removed_and_a_failure_is_retried_later() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("usage-state.json");
        let reporter = RecordingReporter::default();
        reporter
            .outcome
            .lock()
            .unwrap()
            .extend([Err("offline".into()), Ok(UsageDelivery::Stored)]);
        let mut tracker = tracker();
        tracker.record("com.example.app", None, 60.0, "2026-12-01");
        tracker.roll_to("2026-12-02");

        let now = 1_000;
        let report = tracker.due_report(now, "2026-12-02").expect("due report");
        assert_eq!(reporter.send(&report), Err("offline".into()));
        let delay = tracker.fail(&report.day, now, "offline");

        assert_eq!(report.attempts, 0);
        assert_eq!(tracker.state.pending[0].attempts, 1);
        assert_eq!(tracker.state.pending[0].next_attempt_at, now + delay as i64);
        assert!(tracker.due_report(now, "2026-12-02").is_none());
        assert!(tracker
            .due_report(now + delay as i64, "2026-12-02")
            .is_some());

        assert_eq!(reporter.send(&report), Ok(UsageDelivery::Stored));
        tracker.complete(&report.day);
        assert!(tracker.state.pending.is_empty());
        tracker.persist(&path).expect("persists");
    }

    #[test]
    fn a_disabled_response_drops_queued_days_and_pauses_sampling() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("usage-state.json");
        let reporter = RecordingReporter::default();
        reporter
            .outcome
            .lock()
            .unwrap()
            .push_back(Ok(UsageDelivery::Disabled));
        let mut tracker = tracker();
        tracker.record("com.example.app", None, 60.0, "2026-12-01");
        tracker.roll_to("2026-12-02");

        flush_once(
            &mut tracker,
            &path,
            &reporter,
            &Logger::stderr_only(),
            Utc::now(),
        );

        assert!(tracker.state.pending.is_empty());
        assert!(tracker.state.entries.is_empty());
        assert!(tracker.disabled(unix_timestamp(Utc::now())));
        assert!(!tracker.disabled(unix_timestamp(Utc::now()) + DISABLED_RETRY_SECONDS));

        let reloaded = load_state(&path);
        assert!(reloaded.pending.is_empty());
        assert!(reloaded.disabled_until > 0);
    }

    #[test]
    fn a_local_opt_out_drops_queued_days_without_posting() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("usage-state.json");
        let reporter = RecordingReporter::default();
        let mut state = UsageState::default();
        state.pending.push_back(PendingUsageReport {
            day: "2026-12-01".into(),
            entries: vec![UsageEntry {
                application_id: "com.example.app".into(),
                name: None,
                active_seconds: 60.0,
            }],
            server_url: "https://mattrax.test/api".into(),
            device_token: "device-token".into(),
            attempts: 0,
            next_attempt_at: 0,
        });
        let config = UsageConfig {
            enabled: false,
            server_url: "https://mattrax.test/api".into(),
            device_token: "device-token".into(),
            ..UsageConfig::default()
        };
        let mut tracker = UsageTracker::new(state, config, whitelist());

        flush_once(
            &mut tracker,
            &path,
            &reporter,
            &Logger::stderr_only(),
            Utc::now(),
        );

        assert_eq!(reporter.calls.load(AtomicOrdering::SeqCst), 0);
        assert!(tracker.state.pending.is_empty());
        assert!(load_state(&path).pending.is_empty());
    }

    #[test]
    fn pause_forgets_the_previous_sample() {
        let mut tracker = tracker();
        let first = Instant::now();

        assert_eq!(
            tracker.observe(&app("com.example.app"), first, "2026-12-01"),
            0.0
        );
        tracker.pause();
        assert_eq!(
            tracker.observe(
                &app("com.example.app"),
                first + Duration::from_secs(600),
                "2026-12-01"
            ),
            0.0
        );
    }

    #[test]
    fn a_console_sample_only_yields_an_app_with_a_bundle_id() {
        let parsed = parse_console_sample(
            br#"{"active":true,"bundleId":"com.example.app","name":"Example"}"#,
        )
        .expect("sample parses");

        assert_eq!(
            parsed.foreground(),
            Some(ForegroundApp {
                bundle_id: "com.example.app".into(),
                name: Some("Example".into()),
            })
        );
        assert_eq!(
            parse_console_sample(br#"{"active":false}"#)
                .expect("paused sample parses")
                .foreground(),
            None
        );
        assert_eq!(
            parse_console_sample(br#"{"active":true,"name":"No id"}"#)
                .expect("nameless sample parses")
                .foreground(),
            None
        );
        assert!(parse_console_sample(b"not json").is_none());
    }

    #[test]
    fn the_console_helper_arguments_target_the_user_domain() {
        let arguments = console_sample_arguments(501, Path::new("/usr/local/libexec/mattraxd"));

        assert_eq!(
            arguments,
            vec![
                "asuser",
                "501",
                "/usr/local/libexec/mattraxd",
                "agent",
                "usage-sample"
            ]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_live_sampler_returns_a_plausible_frontmost_app_when_one_exists() {
        // Headless CI and a locked screen can legitimately return no app. When
        // one is present its bundle id must pass the same validation that
        // gates reporting, and the session must be describable as active.
        let sampler = LiveForegroundSampler;

        let _active = sampler.session_active(DEFAULT_IDLE_AFTER_SECONDS);

        if let Some(app) = sampler.foreground() {
            assert!(valid_bundle_identifier(&app.bundle_id), "{}", app.bundle_id);
            assert!(app.bundle_id.len() <= 255);
        }
    }
}
