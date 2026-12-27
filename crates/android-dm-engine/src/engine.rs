//! The Android device management runtime.
//!
//! `Engine` owns all management state: enrollment, keys (as aliases in Android
//! Keystore), application-layer encrypted transport, sync, manifest/declaration
//! cache, policy evaluation, setting reconciliation, fact monitoring and
//! persistence. Kotlin only supplies OS capabilities through [`Platform`].

#![expect(
    clippy::disallowed_types,
    reason = "the device shell guards its store and state with std locks, which are never held across an await"
)]
#![expect(
    clippy::disallowed_methods,
    reason = "the device shell runs its own runtime, outside the simulated world"
)]

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use android_dm_declarations::{
    Declaration, DeclarationState, DeclarationStatus, Manifest, StatusReport, evaluate_declarations,
};
use android_dm_policy::conditions::{FactConstraint, Predicate};
use android_dm_policy::registry::SettingKind;
use android_dm_policy::{
    Conditions, DeviceFacts, ManagementMode, Scope, SettingSpec, SettingValue, setting,
};
use android_dm_protocol::envelope;
use android_dm_protocol::{
    Command, CommandAck, CommandId, CommandOutcome, DeviceDescriptor, DiscoveryDocument,
    EncryptedRequest, EncryptedResponse, EnrollLink, EnrollmentCompleteResponse,
    EnrollmentStartResponse, MDM_PREFIX, ManifestChange as WireManifestChange, ROUTE_EVENTS,
    ROUTE_SYNC, ROUTE_UNENROLL_REPORT, ROUTE_UNENROLL_REQUEST, SyncRequest, SyncResponse,
    UnenrollNotice, UnenrollResponse, WELL_KNOWN_ENROLLMENT, parse_enroll_callback,
    parse_enroll_uri,
};
use mttx_domain::{
    Clock, Email, Entropy, EntropyRng, Sha256, SystemClock, SystemEntropy, Timestamp,
};
use mttx_machine::Cx;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::agent::{
    Agent, AgentState, DiscoveryQuery, DiscoveryTarget, Effect, EnrollFlow, EnrollRequest,
    EnrollmentState, Event, KeyFacts, join_mdm,
};
use crate::crypto::{b64_encode, retry_backoff_seconds};
use crate::error::EngineError;
use crate::http::{self, HttpRequest};
use crate::model::{
    CommonSnapshot, DeclarationSnapshot, DeclarationStatusSnapshot, DiscoverySnapshot,
    EnrollmentProgress, Intent, ManagedSnapshot, OsEvent, ProvisioningExtras, Snapshot,
};
use crate::platform::{
    DpmCommand, DpmReleaseCommand, DpmScope, GoogleAdapterRequest, GoogleAdapterResult, KeyBacking,
    ManagementRole, NetworkState, Notification, PackageInstallRequest, PackageInstallResult,
    PackageProvider, Platform, ProvisioningRequest, ProvisioningResult, ScheduledWork,
    SigningAlgorithm,
};
use crate::store::Store;

const DEFAULT_SYNC_INTERVAL_MINUTES: u32 = 60;
const USER_UNENROLL_DISABLED_SETTING: &str = "management.userUnenrollDisabled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceActionCommand {
    Restart,
    Lock,
}

/// Adapts the engine's entropy to the machine crate's.
struct MachineEntropy<'a>(&'a dyn Entropy);

impl mttx_machine::Entropy for MachineEntropy<'_> {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.0.fill_bytes(dst);
    }
}

fn progress_snapshot(flow: &EnrollFlow) -> EnrollmentProgress {
    let (step, plan) = match flow {
        EnrollFlow::Discovering {
            target, requested, ..
        } => {
            return EnrollmentProgress {
                flow: match target {
                    DiscoveryTarget::Email(_) => "email",
                    DiscoveryTarget::EnrollmentUrl { .. } => "token",
                }
                .to_owned(),
                step: "discovering".to_owned(),
                mode: *requested,
                user_code: None,
                authorization_url: None,
                expires_at: None,
                discovery: None,
            };
        }
        EnrollFlow::GeneratingKey(plan) => ("starting", plan),
        EnrollFlow::Signing { plan, .. } | EnrollFlow::Starting { plan, .. } => ("starting", plan),
        EnrollFlow::AwaitingApproval(pending) => ("awaiting_approval", &pending.plan),
        EnrollFlow::Approved(pending) | EnrollFlow::Completing(pending) => {
            ("completing", &pending.plan)
        }
    };
    let pending = match flow {
        EnrollFlow::AwaitingApproval(pending)
        | EnrollFlow::Approved(pending)
        | EnrollFlow::Completing(pending) => Some(pending),
        _ => None,
    };
    EnrollmentProgress {
        flow: if plan.email.is_some() {
            "email"
        } else {
            "token"
        }
        .to_owned(),
        step: step.to_owned(),
        mode: Some(plan.mode),
        user_code: pending.map(|pending| pending.user_code.clone()),
        authorization_url: pending.map(|pending| pending.authorization_url.clone()),
        expires_at: pending.map(|pending| pending.expires_at),
        discovery: plan.discovery.as_ref().map(DiscoverySnapshot::from),
    }
}

fn managed_snapshot(
    state: &PersistedState,
    enrollment: &EnrollmentState,
    sync_in_progress: bool,
) -> ManagedSnapshot {
    ManagedSnapshot {
        server_url: enrollment.server_url.clone(),
        tenant_name: enrollment.tenant_name.clone(),
        tenant_id: enrollment.tenant_id.to_string(),
        device_id: enrollment.device_id.to_string(),
        mode: enrollment.mode,
        last_sync_at: state.last_sync_at,
        sync_in_progress,
        user_unenroll_allowed: user_unenroll_allowed(&state.management_values),
        desired: state
            .desired
            .iter()
            .map(DeclarationSnapshot::from)
            .collect(),
        declarations: state
            .status_report
            .as_ref()
            .map(|report| {
                report
                    .statuses
                    .iter()
                    .map(DeclarationStatusSnapshot::from)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
        device_key: crate::model::DeviceKeySnapshot {
            alias: enrollment.key_alias.clone(),
            backing: enrollment.backing.as_str().to_owned(),
        },
    }
}

fn user_unenroll_allowed(management_values: &BTreeMap<String, SettingValue>) -> bool {
    !matches!(
        management_values.get(USER_UNENROLL_DISABLED_SETTING),
        Some(SettingValue::Bool(true))
    )
}

/// The ledger entry for a setting the engine applied through DPM.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct LedgerEntry {
    pub value: SettingValue,
    pub scope: DpmScope,
    pub declaration_id: Option<String>,
    pub declaration_token: Option<String>,
    pub applied: bool,
    /// The platform's record of what this apply changed. Passed back on release.
    #[serde(default)]
    pub effect: Option<serde_json::Value>,
}

/// All state persisted in SQLite.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct PersistedState {
    pub agent: AgentState,
    pub manifest: Option<Manifest>,
    pub declarations: BTreeMap<String, Declaration>,
    pub status_report: Option<StatusReport>,
    pub reported_status_token: Option<Sha256>,
    pub force_status_report: bool,
    pub desired: Vec<DeclarationStatus>,
    pub facts: DeviceFacts,
    pub ledger: BTreeMap<String, LedgerEntry>,
    pub management_values: BTreeMap<String, SettingValue>,
    pub management_max_sync_interval: Option<u32>,
    pub last_sync_at: Option<Timestamp>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_detail: Option<String>,
    pub pending_command_acks: Vec<CommandAck>,
    pub pending_command: Option<Command>,
    pub key_counter: u64,
    pub next_command_id: u64,
    pub request_sequence: u64,
}

struct Inner {
    platform: Arc<dyn Platform>,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    runtime: tokio::runtime::Runtime,
    store: Mutex<Store>,
    state: Mutex<PersistedState>,
    sync_lock: tokio::sync::Mutex<()>,
    sync_in_progress: AtomicBool,
    started: AtomicBool,
    stop_requested: AtomicBool,
    stop_notify: tokio::sync::Notify,
    sse_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    sse_running: AtomicBool,
}

/// The public engine handle. Cloning is cheap; all clones share one owner of
/// state.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Open the engine with app-private storage under `data_dir`.
    pub fn new(data_dir: PathBuf, platform: Arc<dyn Platform>) -> Result<Self, EngineError> {
        Self::new_with_clock(data_dir, platform, Arc::new(SystemClock))
    }

    /// Open the engine with an injected clock for deterministic testing.
    pub fn new_with_clock(
        data_dir: PathBuf,
        platform: Arc<dyn Platform>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, EngineError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("android-dm-engine")
            .build()
            .map_err(|error| EngineError::new("runtime", error.to_string()))?;
        let store = Store::open(&data_dir.join("android-dm.sqlite"))?;
        let state = match store.load_state()? {
            Some(json) => {
                let mut parsed: PersistedState = serde_json::from_str(&json).map_err(|error| {
                    EngineError::new(
                        "storage_corrupt",
                        format!("could not decode state: {error}"),
                    )
                })?;
                if parsed.declarations.is_empty() {
                    for text in store.load_declarations()? {
                        if let Ok(declaration) = serde_json::from_str::<Declaration>(&text) {
                            parsed
                                .declarations
                                .insert(declaration.id().to_string(), declaration);
                        }
                    }
                }
                parsed
            }
            None => PersistedState::default(),
        };
        Ok(Self {
            inner: Arc::new(Inner {
                platform,
                clock,
                entropy: Arc::new(SystemEntropy),
                runtime,
                store: Mutex::new(store),
                state: Mutex::new(state),
                sync_lock: tokio::sync::Mutex::new(()),
                sync_in_progress: AtomicBool::new(false),
                started: AtomicBool::new(false),
                stop_requested: AtomicBool::new(false),
                stop_notify: tokio::sync::Notify::new(),
                sse_task: Mutex::new(None),
                sse_running: AtomicBool::new(false),
            }),
        })
    }

    /// Start background work and reconcile cached state offline.
    pub fn start(&self) -> Result<(), EngineError> {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.inner.stop_requested.store(false, Ordering::SeqCst);
        let result = self.inner.runtime.block_on(async {
            self.inner.recover_enrollment().await?;
            self.inner.refresh_facts().await?;
            self.inner.reconcile(true).await?;
            self.inner.schedule_current().await;
            Ok::<(), EngineError>(())
        });
        if let Err(error) = &result {
            let _ = self.inner.set_last_error(Some(error));
        }
        self.ensure_sse();
        result
    }

    /// Stop background work. Persisted state remains intact.
    pub fn stop(&self) -> Result<(), EngineError> {
        self.inner.started.store(false, Ordering::SeqCst);
        self.inner.stop_requested.store(true, Ordering::SeqCst);
        self.inner.stop_notify.notify_waiters();
        if let Ok(mut task) = self.inner.sse_task.lock()
            && let Some(handle) = task.take()
        {
            handle.abort();
        }
        self.inner.sse_running.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Build a fresh snapshot of all UI-visible state.
    pub fn snapshot(&self) -> Snapshot {
        self.inner.snapshot()
    }

    /// Submit a UI or enrollment intent and return the updated snapshot.
    pub fn submit_intent(&self, intent: Intent) -> Snapshot {
        let result = self
            .inner
            .runtime
            .block_on(self.inner.handle_intent(intent));
        if let Err(error) = result {
            let _ = self.inner.set_last_error(Some(&error));
        }
        self.ensure_sse();
        self.snapshot()
    }

    /// Handle an OS event and return the updated snapshot.
    pub fn on_event(&self, event: OsEvent) -> Snapshot {
        let trigger_sync = matches!(
            &event,
            OsEvent::BootCompleted | OsEvent::NetworkChanged | OsEvent::PeriodicTick
        );
        let result = self
            .inner
            .runtime
            .block_on(self.inner.handle_os_event(event));
        if let Err(error) = result {
            let _ = self.inner.set_last_error(Some(&error));
        }
        if trigger_sync {
            self.spawn_background_sync();
        }
        self.ensure_sse();
        self.snapshot()
    }

    /// Check whether the device has Play Services and that the optional Google
    /// adapter is usable. Explicit failure codes are returned rather than
    /// silently falling back to another provider.
    pub fn google_adapter(&self, request: GoogleAdapterRequest) -> GoogleAdapterResult {
        self.inner
            .runtime
            .block_on(self.inner.call_google_adapter(request))
    }

    /// Install a package through its explicit provider with capability gating.
    pub fn install_package(&self, request: PackageInstallRequest) -> PackageInstallResult {
        self.inner
            .runtime
            .block_on(self.inner.call_install_package(request))
    }

    fn ensure_sse(&self) {
        if !self.inner.started.load(Ordering::SeqCst)
            || self.inner.stop_requested.load(Ordering::SeqCst)
        {
            return;
        }
        let enrolled = self
            .inner
            .state
            .lock()
            .map(|state| state.agent.enrollment().is_some())
            .unwrap_or(false);
        if !enrolled {
            self.stop_sse();
            return;
        }
        if self.inner.sse_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let handle = self.inner.runtime.spawn(async move {
            inner.sse_loop().await;
        });
        if let Ok(mut task) = self.inner.sse_task.lock()
            && let Some(old) = task.replace(handle)
        {
            old.abort();
        }
    }

    fn stop_sse(&self) {
        if let Ok(mut task) = self.inner.sse_task.lock()
            && let Some(handle) = task.take()
        {
            handle.abort();
        }
        self.inner.sse_running.store(false, Ordering::SeqCst);
    }

    fn spawn_background_sync(&self) {
        if !self.inner.started.load(Ordering::SeqCst)
            || self.inner.stop_requested.load(Ordering::SeqCst)
        {
            return;
        }
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            if let Ok(network) = inner.platform.network_state().await
                && network.online
                && inner
                    .lock_state()
                    .map(|state| state.agent.enrollment().is_some())
                    .unwrap_or(false)
            {
                let _ = inner.sync_now().await;
            }
        });
    }
}

impl Inner {
    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, PersistedState>, EngineError> {
        self.state
            .lock()
            .map_err(|_| EngineError::new("state_poisoned", "engine state lock poisoned"))
    }

    fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, Store>, EngineError> {
        self.store
            .lock()
            .map_err(|_| EngineError::new("storage_poisoned", "engine store lock poisoned"))
    }

    fn state_clone(&self) -> Result<PersistedState, EngineError> {
        self.lock_state().map(|state| state.clone())
    }

    fn persist(&self, state: &PersistedState) -> Result<(), EngineError> {
        let json = serde_json::to_string(state)?;
        let mut rows = Vec::with_capacity(state.declarations.len());
        for (id, declaration) in &state.declarations {
            rows.push((
                id.clone(),
                declaration.token().as_hex().to_owned(),
                serde_json::to_string(declaration)?,
            ));
        }
        self.lock_store()?
            .save_manifest_state(&json, &rows, &self.clock.now().to_string())
    }

    fn update_state<R>(&self, f: impl FnOnce(&mut PersistedState) -> R) -> Result<R, EngineError> {
        let mut state = self.lock_state()?;
        let result = f(&mut state);
        self.persist(&state)?;
        Ok(result)
    }

    fn set_last_error(&self, error: Option<&EngineError>) -> Result<(), EngineError> {
        let code = error.map(|error| error.code.clone());
        let detail = error
            .map(|error| error.message.trim().to_owned())
            .filter(|message| !message.is_empty());
        self.update_state(|state| {
            state.last_error = code;
            state.last_error_detail = detail;
        })
    }

    fn next_command_id(&self) -> Result<String, EngineError> {
        self.update_state(|state| {
            state.next_command_id += 1;
            format!("cmd-{}", state.next_command_id)
        })
    }

    fn snapshot(&self) -> Snapshot {
        let Ok(state) = self.lock_state() else {
            return Snapshot::default();
        };
        let common = CommonSnapshot {
            last_error: state.last_error.clone(),
            last_error_detail: state.last_error_detail.clone(),
        };
        let sync_in_progress = self.sync_in_progress.load(Ordering::SeqCst);
        match &state.agent {
            AgentState::Unenrolled => Snapshot::Unenrolled { common },
            AgentState::Wiped => Snapshot::Wiped { common },
            AgentState::Enrolling(flow) => Snapshot::Enrolling {
                common,
                progress: progress_snapshot(flow),
            },
            AgentState::Enrolled(enrollment) => Snapshot::Enrolled {
                common,
                managed: Box::new(managed_snapshot(&state, enrollment, sync_in_progress)),
            },
            AgentState::Unenrolling(enrollment) => Snapshot::Unenrolling {
                common,
                managed: Box::new(managed_snapshot(&state, enrollment, sync_in_progress)),
            },
        }
    }

    /// Steps the agent machine with `event`, persisting each new state before
    /// its effects run. Effect results are fed back until none are left.
    async fn drive(&self, event: Event) -> Result<(), EngineError> {
        let mut queue = VecDeque::from([event]);
        while let Some(event) = queue.pop_front() {
            let current = self.lock_state()?.agent.clone();
            let entropy = MachineEntropy(&*self.entropy);
            let cx = Cx {
                now: self.machine_now(),
                entropy: &entropy,
            };
            let transition = mttx_machine::run::<Agent>(Some(&current), event, &cx)?;
            let (_, next) = transition.into_parts();
            if let Some(state) = next.state {
                self.update_state(|persisted| persisted.agent = state)?;
            }
            for effect in next.effects {
                if let Some(event) = Box::pin(self.run_effect(effect)).await? {
                    queue.push_back(event);
                }
            }
        }
        Ok(())
    }

    fn machine_now(&self) -> OffsetDateTime {
        let millis = self.clock.now().unix_millis();
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }

    /// Runs one effect. Failures become events, so the machine decides what
    /// they mean; only storage errors are returned.
    async fn run_effect(&self, effect: Effect) -> Result<Option<Event>, EngineError> {
        Ok(match effect {
            Effect::GenerateKey => Some(Event::KeyReady(match self.generate_key(true).await {
                Ok((alias, generated)) => Ok(KeyFacts {
                    alias,
                    public_key_spki_b64: b64_encode(&generated.public_key_spki),
                    backing: generated.backing,
                }),
                Err(error) => Err(error),
            })),
            Effect::Discover(query) => Some(Event::Discovered(self.discover(query).await)),
            Effect::Sign { alias, message } => Some(Event::Signed(
                self.platform
                    .keystore_sign(&alias, &message, SigningAlgorithm::Sha256WithEcdsa)
                    .await
                    .map_err(EngineError::from),
            )),
            Effect::Start { url, request } => {
                let result: Result<EnrollmentStartResponse, EngineError> =
                    http_post_json(&url, &request).await;
                Some(Event::Started(result))
            }
            Effect::Complete { url, request } => {
                let result: Result<EnrollmentCompleteResponse, EngineError> =
                    http_post_json(&url, &request).await;
                Some(Event::Completed(result))
            }
            Effect::DeleteKey { alias } => {
                let _ = self.platform.keystore_delete(&alias).await;
                None
            }
            Effect::RecordError(error) => {
                self.set_last_error(Some(&error))?;
                None
            }
            Effect::ResetManaged => {
                self.update_state(|state| {
                    state.manifest = None;
                    state.declarations.clear();
                    state.status_report = None;
                    state.reported_status_token = None;
                    state.force_status_report = true;
                    state.desired.clear();
                    state.ledger.clear();
                    state.management_values.clear();
                    state.management_max_sync_interval = None;
                    state.last_sync_at = None;
                    state.last_error = None;
                    state.last_error_detail = None;
                    state.pending_command_acks.clear();
                    state.pending_command = None;
                    state.request_sequence = 0;
                })?;
                None
            }
            Effect::Schedule(work) => {
                let _ = self.platform.schedule(&work).await;
                None
            }
            Effect::Notify(notification) => {
                let _ = self.platform.notify(&notification).await;
                None
            }
            Effect::FirstSync => {
                let _ = self.sync_now().await;
                None
            }
        })
    }

    /// Enrollments that were waiting on a request when the process stopped
    /// cannot finish; the machine decides which of them survive a restart.
    async fn recover_enrollment(&self) -> Result<(), EngineError> {
        let enrolling = matches!(self.lock_state()?.agent, AgentState::Enrolling(_));
        if enrolling {
            self.drive(Event::Restarted).await?;
        }
        Ok(())
    }

    /// Reads the device facts an enrollment sends and the role and network it
    /// needs, then steps the machine.
    async fn enroll(&self, request: EnrollRequest) -> Result<(), EngineError> {
        let info = self.platform.device_info().await?;
        let device = DeviceDescriptor {
            model: format!("{} {}", info.manufacturer, info.model)
                .trim()
                .to_owned(),
            os: format!("Android {} (SDK {})", info.os_version, info.sdk_int),
        };
        let role = self.platform.management_role().await?.mode();
        let online = self.platform.network_state().await?.online;
        self.update_state(|state| {
            state.last_error = None;
            state.last_error_detail = None;
        })?;
        self.drive(Event::Enroll {
            request,
            device,
            role,
            online,
        })
        .await
    }

    async fn refresh_facts(&self) -> Result<(), EngineError> {
        let info = self.platform.device_info().await?;
        let role = self.platform.management_role().await?;
        let mode = role.mode().or_else(|| info.management_mode.mode());
        let facts = DeviceFacts {
            os_version: Some(info.os_version.clone()),
            sdk_int: Some(info.sdk_int),
            management_mode: mode,
            capabilities: info.capabilities.clone(),
        };
        self.update_state(|state| state.facts = facts)?;
        Ok(())
    }

    async fn handle_intent(&self, intent: Intent) -> Result<(), EngineError> {
        match intent {
            Intent::SyncNow => {
                let enrolled = self.state_clone()?.agent.enrollment().is_some();
                if !enrolled {
                    return Err(EngineError::new("not_enrolled", "device is not enrolled"));
                }
                self.sync_now().await
            }
            Intent::Unenroll => self.user_unenroll().await,
            Intent::EnrollUri { uri } => self.handle_enroll_uri(&uri).await,
            Intent::EnrollProvisioning { extras } => self.handle_provisioning(extras).await,
            Intent::EnrollEmail { email, mode } => {
                let email = Email::parse(&email)
                    .map_err(|error| EngineError::new("invalid_email", error.to_string()))?;
                self.enroll(EnrollRequest::Email { email, mode }).await
            }
            Intent::EnrollCallback { uri } => self.handle_enroll_callback(&uri).await,
            Intent::ScreenOpened => Ok(()),
        }
    }

    async fn handle_os_event(&self, event: OsEvent) -> Result<(), EngineError> {
        match event {
            OsEvent::BootCompleted => {
                self.refresh_facts().await?;
                self.reconcile(true).await
            }
            OsEvent::NetworkChanged => {
                self.refresh_facts().await?;
                self.reconcile(false).await
            }
            OsEvent::PackageChanged { .. } | OsEvent::ProfileChanged => {
                self.refresh_facts().await?;
                self.reconcile(false).await
            }
            OsEvent::PeriodicTick => {
                self.refresh_facts().await?;
                self.reconcile(false).await
            }
        }
    }

    async fn schedule_current(&self) {
        let state = match self.state_clone() {
            Ok(state) => state,
            Err(_) => return,
        };
        let interval = state
            .management_max_sync_interval
            .unwrap_or(DEFAULT_SYNC_INTERVAL_MINUTES);
        let _ = self
            .platform
            .schedule(&ScheduledWork::PeriodicSync {
                interval_minutes: interval,
            })
            .await;
    }

    async fn prepare_envelope(
        &self,
        enrollment: &EnrollmentState,
        method: &str,
        path: &str,
        plaintext: &[u8],
    ) -> Result<(EncryptedRequest, [u8; 32], [u8; 32]), EngineError> {
        let sequence = self.update_state(|state| {
            state.request_sequence = state.request_sequence.saturating_add(1);
            state.request_sequence
        })?;
        let issued_at = self.clock.now();
        let mut prepared = envelope::prepare_device_request(
            &mut EntropyRng::new(&*self.entropy),
            &enrollment.server_public_key_spki_b64,
            &enrollment.tenant_id,
            &enrollment.device_id,
            &enrollment.server_key_id,
            method,
            path,
            issued_at,
            sequence,
            plaintext,
        )
        .map_err(|error| EngineError::new("envelope", error.to_string()))?;
        let signature = self
            .platform
            .keystore_sign(
                &enrollment.key_alias,
                &prepared.signature_message,
                SigningAlgorithm::Sha256WithEcdsa,
            )
            .await?;
        envelope::finish_device_request(&mut prepared, &envelope::encode_signature(&signature));
        Ok((
            prepared.request,
            prepared.response_key,
            prepared.context_hash,
        ))
    }

    async fn send_encrypted<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        path_suffix: &str,
        payload: &Req,
    ) -> Result<Resp, EngineError> {
        let enrollment = self
            .state_clone()?
            .agent
            .enrollment()
            .cloned()
            .ok_or_else(|| EngineError::new("not_enrolled", "This device is not enrolled."))?;
        let path = format!("{MDM_PREFIX}{path_suffix}");
        let url = join_mdm(&enrollment.server_url, path_suffix);
        let plaintext = serde_json::to_vec(payload)?;
        let (request, response_key, context_hash) = self
            .prepare_envelope(&enrollment, "POST", &path, &plaintext)
            .await?;
        let body = serde_json::to_vec(&request)?;
        let response = http::send(HttpRequest::post_json(url.clone(), &body))
            .await
            .map_err(|error| {
                EngineError::new(
                    error.code,
                    format!("Request to {url} failed: {}", error.message),
                )
            })?;
        let plaintext = match serde_json::from_slice::<EncryptedResponse>(&response.body)
            .ok()
            .and_then(|sealed| envelope::open_response(&response_key, &context_hash, &sealed).ok())
        {
            Some(plaintext) => plaintext,
            None => response.body.clone(),
        };
        if !response.is_success() {
            return Err(response_error(&response, &plaintext));
        }
        serde_json::from_slice(&plaintext).map_err(|error| {
            EngineError::new(
                "invalid_response",
                format!("could not decode response JSON: {error}"),
            )
        })
    }

    async fn sse_loop(self: Arc<Self>) {
        let mut backoff_attempt = 0u32;
        loop {
            if self.stop_requested.load(Ordering::SeqCst) || !self.started.load(Ordering::SeqCst) {
                break;
            }
            let state = match self.state_clone() {
                Ok(state) => state,
                Err(_) => break,
            };
            let Some(enrollment) = state.agent.enrollment().cloned() else {
                break;
            };
            let network = match self.platform.network_state().await {
                Ok(network) => network,
                Err(_) => NetworkState {
                    online: false,
                    metered: false,
                },
            };
            if !network.online {
                if self.wait_or_stop(Duration::from_secs(30)).await {
                    break;
                }
                continue;
            }
            // On connect or reconnect always sync immediately.
            let _ = self.sync_now().await;
            if !self
                .lock_state()
                .map(|state| state.agent.enrollment().is_some())
                .unwrap_or(false)
            {
                break;
            }
            let path = format!("{MDM_PREFIX}{ROUTE_EVENTS}");
            let url = join_mdm(&enrollment.server_url, ROUTE_EVENTS);
            if let Ok((request, response_key, context_hash)) =
                self.prepare_envelope(&enrollment, "GET", &path, &[]).await
            {
                let encoded = match serde_json::to_vec(&request) {
                    Ok(bytes) => b64_encode(&bytes),
                    Err(_) => break,
                };
                let http_request = HttpRequest::get(url)
                    .header("Accept", "text/event-stream")
                    .header("Cache-Control", "no-cache")
                    .header("X-Mattrax-Envelope", encoded);
                if let Ok(mut connection) = http::open_sse(http_request).await {
                    backoff_attempt = 0;
                    loop {
                        if self.stop_requested.load(Ordering::SeqCst) {
                            break;
                        }
                        let next = tokio::time::timeout(
                            Duration::from_secs(120),
                            connection.next_event_data(),
                        )
                        .await;
                        match next {
                            Ok(Ok(Some(data))) => {
                                let valid = serde_json::from_str::<EncryptedResponse>(&data)
                                    .ok()
                                    .and_then(|sealed| {
                                        envelope::open_response(
                                            &response_key,
                                            &context_hash,
                                            &sealed,
                                        )
                                        .ok()
                                    })
                                    .is_some();
                                if valid {
                                    let _ = self.sync_now().await;
                                }
                            }
                            Ok(Ok(None)) | Ok(Err(_)) => break,
                            Err(_) => break,
                        }
                    }
                }
            }
            if self.stop_requested.load(Ordering::SeqCst) {
                break;
            }
            let wait = retry_backoff_seconds(&*self.entropy, backoff_attempt).clamp(1, 300) as u64;
            backoff_attempt = backoff_attempt.saturating_add(1);
            if self.wait_or_stop(Duration::from_secs(wait)).await {
                break;
            }
        }
        self.sse_running.store(false, Ordering::SeqCst);
    }

    async fn wait_or_stop(&self, duration: Duration) -> bool {
        let _ = tokio::time::timeout(duration, self.stop_notify.notified()).await;
        self.stop_requested.load(Ordering::SeqCst)
    }

    async fn sync_now(&self) -> Result<(), EngineError> {
        let _sync_guard = self.sync_lock.lock().await;
        struct Progress<'a>(&'a AtomicBool);
        impl Drop for Progress<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.sync_in_progress.store(true, Ordering::SeqCst);
        let _progress = Progress(&self.sync_in_progress);

        if self.state_clone()?.agent.enrollment().is_none() {
            let error = EngineError::new("not_enrolled", "This device is not enrolled.");
            self.set_last_error(Some(&error))?;
            return Err(error);
        }
        let network = self.platform.network_state().await?;
        if !network.online {
            let error = EngineError::new("offline", "The device has no network connection.");
            self.set_last_error(Some(&error))?;
            return Err(error);
        }
        self.refresh_facts().await?;

        let (request, sent_ack_ids, sent_status_token) = {
            let state = self.lock_state()?;
            let status = state.status_report.as_ref();
            let need_status = status.is_some_and(|report| {
                state.force_status_report
                    || state.reported_status_token.as_ref() != Some(&report.token)
            });
            let statuses = if need_status {
                status.map(|report| report.statuses.clone())
            } else {
                None
            };
            let request = SyncRequest {
                manifest_token: state
                    .manifest
                    .as_ref()
                    .map(|manifest| manifest.token.clone()),
                status_token: status.map(|report| report.token.clone()),
                statuses,
                facts: state.facts.clone(),
                command_acks: state.pending_command_acks.clone(),
            };
            (
                request,
                state
                    .pending_command_acks
                    .iter()
                    .map(|ack| ack.id.clone())
                    .collect::<Vec<_>>(),
                status.map(|report| report.token.clone()),
            )
        };

        let response: SyncResponse = match self.send_encrypted(ROUTE_SYNC, &request).await {
            Ok(response) => response,
            Err(error) => {
                self.set_last_error(Some(&error))?;
                return Err(error);
            }
        };

        self.update_state(|state| {
            state
                .pending_command_acks
                .retain(|ack| !sent_ack_ids.contains(&ack.id));
            if let Some(token) = &sent_status_token
                && response.status_ack == *token
            {
                state.reported_status_token = Some(token.clone());
            }
            state.force_status_report = response.request_status;
            state.last_sync_at = Some(self.clock.now());
            state.last_error = None;
            state.last_error_detail = None;
        })?;

        match &response.manifest {
            WireManifestChange::Unchanged { .. } => {}
            WireManifestChange::Changed {
                manifest,
                declarations,
            } => {
                let state = self.state_clone()?;
                let mut new_cache = BTreeMap::new();
                let incoming: BTreeMap<(String, String), Declaration> = declarations
                    .iter()
                    .map(|declaration| {
                        (
                            (
                                declaration.id().to_string(),
                                declaration.token().as_hex().to_owned(),
                            ),
                            declaration.clone(),
                        )
                    })
                    .collect();
                for reference in &manifest.declarations {
                    let key = (
                        reference.id.to_string(),
                        reference.token.as_hex().to_owned(),
                    );
                    let declaration = incoming.get(&key).cloned().or_else(|| {
                        state
                            .declarations
                            .get(reference.id.as_str())
                            .filter(|existing| existing.token() == &reference.token)
                            .cloned()
                    });
                    let Some(declaration) = declaration else {
                        let error = EngineError::new(
                            "missing_declaration",
                            format!("manifest referenced missing declaration {}", reference.id),
                        );
                        self.set_last_error(Some(&error))?;
                        return Err(error);
                    };
                    new_cache.insert(reference.id.to_string(), declaration);
                }
                // Commit manifest and declarations atomically before evaluating.
                self.update_state(|current| {
                    current.manifest = Some(manifest.clone());
                    current.declarations = new_cache;
                })?;
            }
        }

        let (sync_commands, device_commands): (Vec<&Command>, Vec<&Command>) = response
            .commands
            .iter()
            .partition(|command| matches!(command, Command::Sync { .. }));

        // Server-initiated commands take priority over applying new policy.
        if let Some(command) = device_commands.first() {
            // This check-in already answers any sync request, and the device
            // action may remove the identity needed to acknowledge it later.
            if !sync_commands.is_empty() {
                self.finish_sync_commands(&sync_commands, None).await;
            }
            match command {
                Command::Sync { .. } => {}
                Command::Unenroll { .. } => {
                    self.execute_server_unenroll(command).await;
                    return Ok(());
                }
                Command::Wipe { .. } => {
                    self.execute_server_wipe(command).await;
                    return Ok(());
                }
                Command::Restart { .. } => {
                    self.execute_device_action(command, DeviceActionCommand::Restart)
                        .await;
                    return Ok(());
                }
                Command::Lock { .. } => {
                    self.execute_device_action(command, DeviceActionCommand::Lock)
                        .await;
                    return Ok(());
                }
            }
        }

        // An administrator sync re-applies every setting to repair drift and
        // reports full statuses before the action completes.
        let result = self.reconcile(!sync_commands.is_empty()).await;
        if !sync_commands.is_empty() {
            self.finish_sync_commands(&sync_commands, result.as_ref().err())
                .await;
        }
        if let Err(error) = &result {
            self.set_last_error(Some(error))?;
            return result;
        }

        Ok(())
    }

    async fn reconcile(&self, force_reapply: bool) -> Result<(), EngineError> {
        if force_reapply {
            self.update_state(|state| {
                for entry in state.ledger.values_mut() {
                    entry.applied = false;
                }
            })?;
        }
        let state = self.state_clone()?;
        let facts = state.facts.clone();
        let mode = facts
            .management_mode
            .or_else(|| state.agent.enrollment().map(|value| value.mode))
            .unwrap_or(ManagementMode::DeviceOwner);
        let sdk = facts.sdk_int.unwrap_or(0);
        let declarations_list: Vec<Declaration> = state.declarations.values().cloned().collect();
        let mut outcome = evaluate_manifest(&declarations_list, &facts, mode, sdk);

        // Preserve previous state for a declaration that is now unsupported
        // (unknown setting or unsupported predicate): never partially apply it,
        // and do not release what the same logical declaration previously set.
        for (setting_key, entry) in &state.ledger {
            let Some(declaration_id) = &entry.declaration_id else {
                continue;
            };
            let is_unsupported = outcome
                .statuses
                .get(declaration_id)
                .is_some_and(|status| matches!(status.state, DeclarationState::Unsupported { .. }));
            if is_unsupported && !outcome.merged.contains_key(setting_key) {
                outcome
                    .merged
                    .insert(setting_key.clone(), entry.value.clone());
                outcome.source_map.entry(setting_key.clone()).or_insert((
                    declaration_id.clone(),
                    entry.declaration_token.clone().unwrap_or_default(),
                ));
            }
        }

        // Desired pre-apply statuses for the snapshot.
        let desired_statuses = outcome.desired.clone();
        self.update_state(|state| state.desired = desired_statuses)?;

        let mut failed = BTreeMap::new();
        self.reconcile_settings(&outcome, mode, sdk, &mut failed)
            .await?;

        let final_statuses = finalize_statuses(&outcome, &state.declarations, &failed);
        let report = StatusReport::new(final_statuses);
        self.update_state(|state| {
            state.status_report = Some(report);
        })?;
        Ok(())
    }

    async fn reconcile_settings(
        &self,
        outcome: &EvaluationOutcome,
        mode: ManagementMode,
        _sdk: u32,
        failed: &mut BTreeMap<String, String>,
    ) -> Result<(), EngineError> {
        let state = self.state_clone()?;
        let previous_ledger = state.ledger.clone();

        // Release settings that are no longer desired.
        for (key, entry) in &previous_ledger {
            if outcome.merged.contains_key(key) || key.starts_with("management.") {
                continue;
            }
            let Some(spec) = setting(key) else {
                // Unknown cached setting cannot be released meaningfully;
                // drop it from the ledger.
                self.update_state(|state| {
                    state.ledger.remove(key);
                })?;
                continue;
            };
            if !spec.releasable {
                // Android cannot restore this value to a previous default.
                // Stop managing it without pretending it was released.
                self.update_state(|state| {
                    state.ledger.remove(key);
                })?;
                continue;
            }
            let command_id = self.next_command_id()?;
            let command = DpmReleaseCommand {
                command_id,
                scope: entry.scope,
                setting: key.clone(),
                effect: entry.effect.clone(),
            };
            match self.platform.dpm_release(&command).await {
                Ok(result) if result.ok => {
                    self.update_state(|state| {
                        state.ledger.remove(key);
                    })?;
                }
                Ok(result) => {
                    failed.insert(
                        key.clone(),
                        result.code.unwrap_or_else(|| "release_failed".to_owned()),
                    );
                }
                Err(error) => {
                    failed.insert(key.clone(), error.code);
                }
            }
        }

        // Release management settings that are no longer desired.
        let removed_management: Vec<String> = state
            .management_values
            .keys()
            .filter(|key| !outcome.merged.contains_key(*key))
            .cloned()
            .collect();
        for key in removed_management {
            if key == "management.maximumSyncIntervalMinutes" {
                let _ = self
                    .platform
                    .schedule(&ScheduledWork::PeriodicSync {
                        interval_minutes: DEFAULT_SYNC_INTERVAL_MINUTES,
                    })
                    .await;
                self.update_state(|state| {
                    state.management_values.remove(&key);
                    state.management_max_sync_interval = None;
                })?;
            } else {
                self.update_state(|state| {
                    state.management_values.remove(&key);
                })?;
            }
        }

        for (key, value) in &outcome.merged {
            let (declaration_id, declaration_token) = outcome
                .source_map
                .get(key)
                .cloned()
                .map_or((None, None), |(id, token)| (Some(id), Some(token)));
            if key.starts_with("management.") {
                if state
                    .management_values
                    .get(key)
                    .is_some_and(|existing| existing == value)
                {
                    continue;
                }
                match self
                    .apply_management_setting(key, value, state.agent.enrollment())
                    .await
                {
                    Ok(()) => {
                        let interval = match (key.as_str(), value) {
                            (
                                "management.maximumSyncIntervalMinutes",
                                SettingValue::UInt(minutes),
                            ) => Some((*minutes).clamp(1, 10_080) as u32),
                            _ => None,
                        };
                        self.update_state(|state| {
                            state.management_values.insert(key.clone(), value.clone());
                            if key == "management.maximumSyncIntervalMinutes" {
                                state.management_max_sync_interval = interval;
                            }
                        })?;
                    }
                    Err(code) => {
                        failed.insert(key.clone(), code);
                    }
                }
                continue;
            }
            let Some(spec) = setting(key) else {
                failed.insert(key.clone(), "unknown_setting".to_owned());
                continue;
            };
            let scope = command_scope(spec, mode);
            let existing = previous_ledger.get(key);
            if existing
                .is_some_and(|entry| entry.applied && entry.value == *value && entry.scope == scope)
            {
                continue;
            }
            let command_id = self.next_command_id()?;
            // The platform's record of the value this apply replaces, so it can
            // undo exactly what that value changed.
            let previous_effect = existing.and_then(|entry| entry.effect.clone());
            // Write the planned ledger entry before the external DPM effect.
            self.update_state(|state| {
                state.ledger.insert(
                    key.clone(),
                    LedgerEntry {
                        value: value.clone(),
                        scope,
                        declaration_id: declaration_id.clone(),
                        declaration_token: declaration_token.clone(),
                        applied: false,
                        effect: previous_effect.clone(),
                    },
                );
            })?;
            let command = DpmCommand {
                command_id,
                scope,
                setting: key.clone(),
                value: value.to_json(),
                disruptive: spec.disruptive,
                effect: previous_effect,
            };
            match self.platform.dpm_apply(&command).await {
                Ok(result) if result.ok => {
                    let effect = result.effect;
                    self.update_state(|state| {
                        if let Some(entry) = state.ledger.get_mut(key) {
                            entry.applied = true;
                            entry.effect = effect;
                        }
                    })?;
                }
                Ok(result) => {
                    let code = result.code.unwrap_or_else(|| "apply_failed".to_owned());
                    failed.insert(key.clone(), code);
                    self.update_state(|state| {
                        if let Some(previous) = previous_ledger.get(key) {
                            state.ledger.insert(key.clone(), previous.clone());
                        } else {
                            state.ledger.remove(key);
                        }
                    })?;
                }
                Err(error) => {
                    failed.insert(key.clone(), error.code);
                    self.update_state(|state| {
                        if let Some(previous) = previous_ledger.get(key) {
                            state.ledger.insert(key.clone(), previous.clone());
                        } else {
                            state.ledger.remove(key);
                        }
                    })?;
                }
            }
        }
        Ok(())
    }

    async fn apply_management_setting(
        &self,
        key: &str,
        value: &SettingValue,
        enrollment: Option<&EnrollmentState>,
    ) -> Result<(), String> {
        match (key, value) {
            ("management.maximumSyncIntervalMinutes", SettingValue::UInt(minutes)) => {
                let interval = (*minutes).clamp(1, 10_080) as u32;
                match self
                    .platform
                    .schedule(&ScheduledWork::PeriodicSync {
                        interval_minutes: interval,
                    })
                    .await
                {
                    Ok(()) => Ok(()),
                    Err(error) => Err(error.code),
                }
            }
            ("management.requireStrongBox", SettingValue::Bool(required)) => {
                if *required
                    && enrollment
                        .as_ref()
                        .is_some_and(|enrollment| enrollment.backing != KeyBacking::Strongbox)
                {
                    Err("key_not_strongbox".to_owned())
                } else {
                    Ok(())
                }
            }
            ("management.playIntegrityEnabled", SettingValue::Bool(_)) => Ok(()),
            ("management.userUnenrollDisabled", SettingValue::Bool(_)) => Ok(()),
            _ => Err("unsupported_management_setting".to_owned()),
        }
    }

    async fn handle_enroll_uri(&self, raw: &str) -> Result<(), EngineError> {
        let link = parse_enroll_uri(raw)
            .map_err(|error| EngineError::new("invalid_enroll_uri", error.to_string()))?;
        match link {
            EnrollLink::Setup => Ok(()),
            EnrollLink::Token {
                server,
                key_pin,
                token,
                mode,
            } => {
                self.enroll(EnrollRequest::Token {
                    server_url: server,
                    key_pin,
                    token,
                    mode,
                })
                .await
            }
            EnrollLink::Url {
                server,
                token,
                key_pin,
                mode,
            } => {
                self.enroll(EnrollRequest::Url {
                    server_url: server,
                    token,
                    key_pin,
                    mode,
                })
                .await
            }
            EnrollLink::Email { email, mode } => {
                self.enroll(EnrollRequest::Email { email, mode }).await
            }
        }
    }

    async fn handle_provisioning(&self, extras: ProvisioningExtras) -> Result<(), EngineError> {
        if let Some(uri) = extras.uri.as_deref().filter(|uri| !uri.trim().is_empty()) {
            return self.handle_enroll_uri(uri).await;
        }
        if let Some(url) = extras.url.as_deref().filter(|url| !url.trim().is_empty()) {
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            serializer.append_pair("v", "2").append_pair("url", url);
            if let Some(key) = &extras.key {
                serializer.append_pair("key", key);
            }
            if let Some(mode) = extras.mode {
                serializer.append_pair("mode", mode.as_str());
            }
            let uri = format!("mattrax://enroll?{}", serializer.finish());
            return self.handle_enroll_uri(&uri).await;
        }
        let server = extras
            .server
            .ok_or_else(|| EngineError::new("invalid_provisioning_extras", "missing server"))?;
        let token = extras
            .token
            .ok_or_else(|| EngineError::new("invalid_provisioning_extras", "missing token"))?;
        let key = extras
            .key
            .ok_or_else(|| EngineError::new("invalid_provisioning_extras", "missing key pin"))?;
        let mode = extras
            .mode
            .ok_or_else(|| EngineError::new("invalid_provisioning_extras", "missing mode"))?;
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("v", "2")
            .append_pair("server", &server)
            .append_pair("key", &key)
            .append_pair("token", &token)
            .append_pair(
                "mode",
                match mode {
                    ManagementMode::DeviceOwner => "device_owner",
                    ManagementMode::WorkProfile => "work_profile",
                },
            );
        let uri = format!("mattrax://enroll?{}", serializer.finish());
        self.handle_enroll_uri(&uri).await
    }

    async fn discover(&self, query: DiscoveryQuery) -> Result<DiscoveryDocument, EngineError> {
        match query {
            DiscoveryQuery::Domain(domain) => self.discover_domain(&domain).await,
            DiscoveryQuery::Token { server_url, token } => {
                discover_token(&server_url, &token).await
            }
        }
    }

    async fn discover_domain(&self, domain: &str) -> Result<DiscoveryDocument, EngineError> {
        let lookup = format!("androidenrollment.{domain}");
        let records = self.platform.dns_lookup(&lookup).await.map_err(|error| {
            if error.code == "dns_not_found" {
                EngineError::new(
                    "discovery_not_found",
                    format!("No DNS record was found for {lookup}."),
                )
            } else {
                EngineError::new(
                    error.code,
                    format!("DNS lookup for {lookup} failed: {}", error.message),
                )
            }
        })?;
        let target = records
            .iter()
            .map(|record| record.trim().trim_end_matches('.').to_owned())
            .find(|record| !record.is_empty())
            .ok_or_else(|| {
                EngineError::new(
                    "discovery_not_found",
                    format!("No DNS record was found for {lookup}."),
                )
            })?;
        if target.contains('/')
            || target.contains('?')
            || target.contains('#')
            || target.chars().any(char::is_whitespace)
        {
            return Err(EngineError::new(
                "discovery_not_found",
                format!("The DNS record for {lookup} is not a valid host name: {target}."),
            ));
        }
        let encoded: String = url::form_urlencoded::byte_serialize(domain.as_bytes()).collect();
        let label = format!("https://{target}{WELL_KNOWN_ENROLLMENT}");
        let mut document = fetch_discovery(&format!("{label}?domain={encoded}"), &label).await?;
        let described = document.domain.as_deref().map(str::to_ascii_lowercase);
        if described.as_deref() != Some(domain) {
            return Err(EngineError::new(
                "discovery_domain_mismatch",
                format!(
                    "The discovery response described domain '{}' instead of '{domain}'.",
                    described.unwrap_or_default()
                ),
            ));
        }
        document.domain = described;
        Ok(document)
    }

    async fn handle_enroll_callback(&self, raw: &str) -> Result<(), EngineError> {
        let callback = parse_enroll_callback(raw)
            .map_err(|error| EngineError::new("invalid_enroll_callback", error.to_string()))?;
        self.drive(Event::Callback(callback)).await
    }

    async fn generate_key(
        &self,
        prefer_strongbox: bool,
    ) -> Result<(String, crate::platform::GeneratedKey), EngineError> {
        // Persist the counter before generating the key so an alias is never
        // reused after a crash.
        let counter = self.update_state(|state| {
            state.key_counter += 1;
            state.key_counter
        })?;
        let alias = format!("dev-key-{counter}");
        let generated = self
            .platform
            .keystore_generate(&alias, prefer_strongbox)
            .await?;
        Ok((alias, generated))
    }

    async fn acknowledge_command(
        &self,
        command: &Command,
        outcome: CommandOutcome,
        detail: Option<String>,
    ) {
        let received = outcome == CommandOutcome::Received;
        let ack = CommandAck {
            id: command.id().clone(),
            outcome,
            detail,
        };
        let _ = self.update_state(|state| {
            if received {
                state.pending_command = Some(command.clone());
            }
            state.pending_command_acks.push(ack.clone());
        });
        let _ = self.send_sync_acks(vec![ack]).await;
    }

    async fn execute_server_unenroll(&self, command: &Command) {
        // 1. Acknowledge receipt before destructive cleanup.
        self.acknowledge_command(command, CommandOutcome::Received, None)
            .await;

        let _ = self.drive(Event::Unenroll).await;

        // 2. Release managed settings.
        let _ = self.release_all_settings().await;

        // 3. Report completion while the certificate is still usable.
        self.report_unenroll("server_command").await;

        // 4. Clear local state before deleting the key.
        self.clear_local_and_delete_keys(Event::Released).await;
        self.notify_unmanaged().await;
    }

    async fn execute_server_wipe(&self, command: &Command) {
        let role = match self.platform.management_role().await {
            Ok(role) => role,
            Err(error) => {
                self.acknowledge_command(command, CommandOutcome::Failed, Some(error.code))
                    .await;
                return;
            }
        };
        if role == ManagementRole::None {
            self.acknowledge_command(
                command,
                CommandOutcome::Unsupported,
                Some("unsupported_management_role".to_owned()),
            )
            .await;
            return;
        }

        // 1. Acknowledge receipt before the destructive wipe.
        self.acknowledge_command(command, CommandOutcome::Received, None)
            .await;

        let _ = self.drive(Event::Unenroll).await;

        // 2. Release managed settings.
        let _ = self.release_all_settings().await;

        // 3. Report completion while the certificate is still usable.
        self.report_unenroll("server_command_factory_reset").await;

        // 4. Clear local state before deleting the key.
        self.clear_local_and_delete_keys(Event::Wipe).await;
        self.notify_unmanaged().await;

        // 5. Wipe only after the server has been informed. In work-profile
        // mode this removes the profile, which is effectively an unenroll.
        let _ = self.platform.device_wipe().await;
    }

    async fn execute_device_action(&self, command: &Command, action: DeviceActionCommand) {
        let role = match self.platform.management_role().await {
            Ok(role) => role,
            Err(error) => {
                self.acknowledge_command(command, CommandOutcome::Failed, Some(error.code))
                    .await;
                return;
            }
        };
        let allowed = match action {
            DeviceActionCommand::Restart => role == ManagementRole::DeviceOwner,
            DeviceActionCommand::Lock => role != ManagementRole::None,
        };
        if !allowed {
            let detail = match action {
                DeviceActionCommand::Restart => "restart_requires_device_owner",
                DeviceActionCommand::Lock => "unsupported_management_role",
            };
            self.acknowledge_command(
                command,
                CommandOutcome::Unsupported,
                Some(detail.to_owned()),
            )
            .await;
            return;
        }

        // Acknowledge receipt before the device action is executed.
        self.acknowledge_command(command, CommandOutcome::Received, None)
            .await;
        let result = match action {
            DeviceActionCommand::Restart => self.platform.device_reboot().await,
            DeviceActionCommand::Lock => self.platform.device_lock().await,
        };
        match result {
            Ok(()) => {
                self.acknowledge_command(command, CommandOutcome::Completed, None)
                    .await;
            }
            Err(error) => {
                self.acknowledge_command(command, CommandOutcome::Failed, Some(error.code))
                    .await;
            }
        }
    }

    async fn report_unenroll(&self, reason: &str) {
        let report = UnenrollNotice {
            reason: Some(reason.to_owned()),
        };
        let _: Result<UnenrollResponse, EngineError> =
            self.send_encrypted(ROUTE_UNENROLL_REPORT, &report).await;
    }

    async fn clear_local_and_delete_keys(&self, event: Event) {
        let _ = self.drive(event).await;
    }

    async fn notify_unmanaged(&self) {
        let _ = self
            .platform
            .notify(&Notification {
                id: "mattrax".to_owned(),
                title: "Mattrax".to_owned(),
                text: "No longer managed".to_owned(),
                ongoing: false,
            })
            .await;
    }

    async fn user_unenroll(&self) -> Result<(), EngineError> {
        let state = self.state_clone()?;
        if !user_unenroll_allowed(&state.management_values) {
            return Err(EngineError::new(
                "user_unenroll_disabled",
                "your administrator has disabled user-initiated unenroll",
            ));
        }
        // Notify the server best-effort before deleting the local key.
        if state.agent.enrollment().is_some() {
            let request = UnenrollNotice {
                reason: Some("user".to_owned()),
            };
            let _: Result<UnenrollResponse, EngineError> =
                self.send_encrypted(ROUTE_UNENROLL_REQUEST, &request).await;
        }
        let _ = self.drive(Event::Unenroll).await;
        let _ = self.release_all_settings().await;
        self.clear_local_and_delete_keys(Event::Released).await;
        let _ = self
            .platform
            .notify(&Notification {
                id: "mattrax".to_owned(),
                title: "Mattrax".to_owned(),
                text: "No longer managed".to_owned(),
                ongoing: false,
            })
            .await;
        Ok(())
    }

    /// Acknowledge server sync requests as completed, or failed with the
    /// reconcile error, sending the full status report with the result.
    async fn finish_sync_commands(&self, commands: &[&Command], error: Option<&EngineError>) {
        let acks: Vec<CommandAck> = commands
            .iter()
            .map(|command| CommandAck {
                id: command.id().clone(),
                outcome: if error.is_some() {
                    CommandOutcome::Failed
                } else {
                    CommandOutcome::Completed
                },
                detail: error.map(|error| error.code.clone()),
            })
            .collect();
        let _ = self.update_state(|state| {
            state.pending_command_acks.extend(acks.iter().cloned());
            state.force_status_report = true;
        });
        let _ = self.send_acks(acks, true).await;
    }

    async fn send_sync_acks(&self, acks: Vec<CommandAck>) -> Result<(), EngineError> {
        self.send_acks(acks, false).await
    }

    async fn send_acks(
        &self,
        acks: Vec<CommandAck>,
        include_statuses: bool,
    ) -> Result<(), EngineError> {
        let state = self.state_clone()?;
        if state.agent.enrollment().is_none() {
            return Ok(());
        }
        let request = SyncRequest {
            manifest_token: state
                .manifest
                .as_ref()
                .map(|manifest| manifest.token.clone()),
            status_token: state
                .status_report
                .as_ref()
                .map(|report| report.token.clone()),
            statuses: include_statuses
                .then(|| {
                    state
                        .status_report
                        .as_ref()
                        .map(|report| report.statuses.clone())
                })
                .flatten(),
            facts: state.facts.clone(),
            command_acks: acks.clone(),
        };
        let sent_status_token = request.statuses.as_ref().and(request.status_token.clone());
        let response: SyncResponse = self.send_encrypted(ROUTE_SYNC, &request).await?;
        let ids: Vec<CommandId> = acks.iter().map(|ack| ack.id.clone()).collect();
        self.update_state(|state| {
            state
                .pending_command_acks
                .retain(|pending| !ids.contains(&pending.id));
            if let Some(token) = &sent_status_token
                && response.status_ack == *token
            {
                state.reported_status_token = Some(token.clone());
                state.force_status_report = response.request_status;
            }
        })?;
        Ok(())
    }

    async fn release_all_settings(&self) -> Result<(), EngineError> {
        let ledger = self.state_clone()?.ledger;
        for (setting_key, entry) in ledger {
            let command_id = self.next_command_id()?;
            let command = DpmReleaseCommand {
                command_id,
                scope: entry.scope,
                setting: setting_key.clone(),
                effect: entry.effect.clone(),
            };
            let _ = self.platform.dpm_release(&command).await;
            self.update_state(|state| {
                state.ledger.remove(&setting_key);
            })?;
        }
        Ok(())
    }

    async fn call_google_adapter(&self, request: GoogleAdapterRequest) -> GoogleAdapterResult {
        let Ok(info) = self.platform.device_info().await else {
            return GoogleAdapterResult::failure(
                "device_info_unavailable",
                "could not read device capabilities",
            );
        };
        if !info.capabilities.contains("play_services") {
            return GoogleAdapterResult::failure(
                "play_services_missing",
                "Google Play Services is not installed on this device",
            );
        }
        match self.platform.google_adapter(&request).await {
            Ok(mut result) => {
                if !result.ok && result.code.is_none() {
                    result.code = Some("managed_google_play_unavailable".to_owned());
                }
                result
            }
            Err(error) => GoogleAdapterResult::failure(error.code, error.message),
        }
    }

    async fn call_install_package(&self, request: PackageInstallRequest) -> PackageInstallResult {
        let Ok(info) = self.platform.device_info().await else {
            return PackageInstallResult::failure(
                "device_info_unavailable",
                "could not read device capabilities",
            );
        };
        match request.provider {
            PackageProvider::ManagedGooglePlay => {
                if !info.capabilities.contains("play_services") {
                    return PackageInstallResult::failure(
                        "play_services_missing",
                        "Google Play Services is missing; deploy a self-hosted APK for this device",
                    );
                }
                if !info.capabilities.contains("play_store") {
                    return PackageInstallResult::failure(
                        "managed_google_play_unavailable",
                        "Google Play Store is unavailable; deploy a self-hosted APK for this device",
                    );
                }
            }
            PackageProvider::SelfHostedApk => {
                if !info.capabilities.contains("package_installer") {
                    return PackageInstallResult::failure(
                        "package_installer_unavailable",
                        "this device does not allow package installation",
                    );
                }
            }
        }
        let platform_request = PackageInstallRequest {
            package: request.package,
            provider: request.provider,
            version: request.version,
            url: request.url,
            checksum: request.checksum,
        };
        match self.platform.install_package(&platform_request).await {
            Ok(result) => result,
            Err(error) => PackageInstallResult::failure(error.code, error.message),
        }
    }

    /// Provisioning hand-off wrapper used by tests and the shell.
    #[allow(dead_code)]
    async fn start_provisioning(
        &self,
        request: ProvisioningRequest,
    ) -> Result<ProvisioningResult, EngineError> {
        Ok(self.platform.start_provisioning(&request).await?)
    }
}

struct EvaluationOutcome {
    statuses: BTreeMap<String, DeclarationStatus>,
    desired: Vec<DeclarationStatus>,
    merged: BTreeMap<String, SettingValue>,
    source_map: BTreeMap<String, (String, String)>,
}

fn evaluate_manifest(
    declarations: &[Declaration],
    facts: &DeviceFacts,
    mode: ManagementMode,
    sdk_int: u32,
) -> EvaluationOutcome {
    let mut unsupported_reasons: BTreeMap<String, String> = BTreeMap::new();
    let mut filtered = Vec::new();
    for declaration in declarations {
        match validate_declaration(declaration) {
            Ok(()) => filtered.push(declaration.clone()),
            Err(reason) => {
                unsupported_reasons.insert(declaration.id().to_string(), reason);
            }
        }
    }

    let mut evaluation = evaluate_declarations(&filtered, facts);
    loop {
        let status_by_id: BTreeMap<String, &DeclarationStatus> = evaluation
            .statuses
            .iter()
            .map(|status| (status.id.to_string(), status))
            .collect();
        let mut rejected_id: Option<String> = None;
        for declaration in &filtered {
            let (Declaration::Configuration { .. } | Declaration::Management { .. }) = declaration
            else {
                continue;
            };
            let active = status_by_id
                .get(declaration.id().as_str())
                .is_some_and(|status| matches!(status.state, DeclarationState::Active));
            if !active {
                continue;
            }
            if let Err(reason) = device_support(declaration, facts, mode, sdk_int) {
                unsupported_reasons.insert(declaration.id().to_string(), reason);
                rejected_id = Some(declaration.id().to_string());
                break;
            }
        }
        let Some(rejected_id) = rejected_id else {
            break;
        };
        filtered.retain(|candidate| candidate.id().as_str() != rejected_id);
        evaluation = evaluate_declarations(&filtered, facts);
    }

    let eval_statuses: BTreeMap<String, DeclarationStatus> = evaluation
        .statuses
        .iter()
        .cloned()
        .map(|status| (status.id.to_string(), status))
        .collect();

    let mut statuses: BTreeMap<String, DeclarationStatus> = BTreeMap::new();
    for declaration in declarations {
        let id = declaration.id().to_string();
        let token = declaration.token().clone();
        if let Some(reason) = unsupported_reasons.get(&id) {
            statuses.insert(
                id.clone(),
                DeclarationStatus {
                    id: declaration.id().clone(),
                    token,
                    state: DeclarationState::Unsupported {
                        reason: reason.clone(),
                    },
                },
            );
            continue;
        }
        if let Some(status) = eval_statuses.get(&id) {
            statuses.insert(id, status.clone());
            continue;
        }
        // A configuration declaration has no status from evaluate_declarations
        // when no active activation points at it. Report it as inactive, or as
        // unsupported if its activation was unsupported.
        let state = match declaration {
            Declaration::Configuration { .. } => {
                let mut unsupported_reason = None;
                for other in declarations {
                    if let Declaration::Activation { targets, .. } = other
                        && targets.contains(declaration.id())
                    {
                        if let Some(status) = eval_statuses.get(other.id().as_str())
                            && let DeclarationState::Unsupported { reason } = &status.state
                        {
                            unsupported_reason = Some(reason.clone());
                            break;
                        }
                        if let Some(reason) = unsupported_reasons.get(other.id().as_str()) {
                            unsupported_reason = Some(reason.clone());
                            break;
                        }
                    }
                }
                match unsupported_reason {
                    Some(reason) => DeclarationState::Unsupported { reason },
                    None => DeclarationState::Inactive,
                }
            }
            _ => DeclarationState::Inactive,
        };
        statuses.insert(
            id,
            DeclarationStatus {
                id: declaration.id().clone(),
                token,
                state,
            },
        );
    }

    let conflicts = evaluation.conflicts.clone();
    let mut merged = evaluation.settings.clone();
    for conflict in &conflicts {
        merged.remove(&conflict.setting);
        for declaration in declarations {
            if let Declaration::Configuration { id, settings, .. }
            | Declaration::Management { id, settings, .. } = declaration
                && settings.contains_key(&conflict.setting)
                && let Some(status) = statuses.get_mut(id.as_str())
                && matches!(status.state, DeclarationState::Active)
            {
                status.state = DeclarationState::Failed {
                    code: "conflicting-settings".to_owned(),
                };
            }
        }
    }

    let mut source_map = BTreeMap::new();
    for declaration in declarations {
        let settings = match declaration {
            Declaration::Configuration { settings, .. }
            | Declaration::Management { settings, .. } => settings,
            Declaration::Activation { .. } => continue,
        };
        let is_active = statuses
            .get(declaration.id().as_str())
            .is_some_and(|status| matches!(status.state, DeclarationState::Active));
        if !is_active {
            continue;
        }
        for key in settings.keys() {
            if merged.contains_key(key) {
                source_map.entry(key.clone()).or_insert_with(|| {
                    (
                        declaration.id().to_string(),
                        declaration.token().as_hex().to_owned(),
                    )
                });
            }
        }
    }

    let desired: Vec<DeclarationStatus> = statuses.values().cloned().collect();
    EvaluationOutcome {
        statuses,
        desired,
        merged,
        source_map,
    }
}

fn finalize_statuses(
    outcome: &EvaluationOutcome,
    declarations: &BTreeMap<String, Declaration>,
    failed: &BTreeMap<String, String>,
) -> Vec<DeclarationStatus> {
    let mut statuses = outcome.statuses.clone();
    for declaration in declarations.values() {
        let id = declaration.id().to_string();
        let Some(status) = statuses.get_mut(&id) else {
            continue;
        };
        if let DeclarationState::Active = status.state {
            let keys: Vec<&String> = match declaration {
                Declaration::Configuration { settings, .. }
                | Declaration::Management { settings, .. } => settings.keys().collect(),
                Declaration::Activation { .. } => Vec::new(),
            };
            if let Some(code) = keys.iter().find_map(|key| failed.get(*key)) {
                status.state = DeclarationState::Failed { code: code.clone() };
            } else if !keys.is_empty() {
                status.state = DeclarationState::Applied;
            }
        }
    }
    statuses.into_values().collect()
}

fn validate_declaration(declaration: &Declaration) -> Result<(), String> {
    let conditions: Option<&Conditions> = match declaration {
        Declaration::Activation { conditions, .. } => conditions.as_ref(),
        Declaration::Management { conditions, .. } => conditions.as_ref(),
        Declaration::Configuration { .. } => None,
    };
    if let Some(conditions) = conditions
        && let Some(reason) = unsupported_condition(conditions)
    {
        return Err(reason);
    }
    let settings = match declaration {
        Declaration::Configuration { settings, .. } | Declaration::Management { settings, .. } => {
            settings
        }
        Declaration::Activation { .. } => return Ok(()),
    };
    for (key, value) in settings {
        let Some(spec) = setting(key) else {
            return Err(format!("unknown_setting:{key}"));
        };
        if !value_matches_kind(spec.kind, value) {
            return Err(format!("invalid_setting_value:{key}"));
        }
    }
    Ok(())
}

fn unsupported_condition(conditions: &Conditions) -> Option<String> {
    let predicate: Predicate = conditions.compile_predicate();
    for constraint in predicate.constraints {
        if let FactConstraint::Unsupported { reason, .. } = constraint {
            return Some(reason);
        }
    }
    None
}

fn value_matches_kind(kind: SettingKind, value: &SettingValue) -> bool {
    matches!(
        (kind, value),
        (SettingKind::Bool, SettingValue::Bool(_))
            | (SettingKind::Enum, SettingValue::Enum(_))
            | (SettingKind::UInt, SettingValue::UInt(_))
            | (SettingKind::Strings, SettingValue::Strings(_))
            | (SettingKind::Networks, SettingValue::Networks(_))
            | (SettingKind::Grants, SettingValue::Grants(_))
            | (SettingKind::Map, SettingValue::Map(_))
            | (SettingKind::Json, SettingValue::Json(_))
    )
}

fn device_support(
    declaration: &Declaration,
    facts: &DeviceFacts,
    mode: ManagementMode,
    sdk_int: u32,
) -> Result<(), String> {
    let settings = match declaration {
        Declaration::Configuration { settings, .. } | Declaration::Management { settings, .. } => {
            settings
        }
        Declaration::Activation { .. } => return Ok(()),
    };
    for key in settings.keys() {
        let Some(spec) = setting(key) else {
            return Err(format!("unknown_setting:{key}"));
        };
        if let Some(reason) = device_setting_support(spec, facts, mode, sdk_int) {
            return Err(reason);
        }
    }
    Ok(())
}

fn device_setting_support(
    spec: &SettingSpec,
    facts: &DeviceFacts,
    mode: ManagementMode,
    sdk_int: u32,
) -> Option<String> {
    if !spec.modes.contains(&mode) {
        return Some(
            if spec.scope == Scope::Device && mode == ManagementMode::WorkProfile {
                "unsupported_scope".to_owned()
            } else {
                "unsupported_management_mode".to_owned()
            },
        );
    }
    if sdk_int < spec.min_api {
        return Some("unsupported_android_version".to_owned());
    }
    if let Some(capability) = spec.requires_capability
        && !facts.capability(capability)
    {
        return Some(if capability == "play_services" {
            "play_services_missing".to_owned()
        } else {
            format!("{capability}_missing")
        });
    }
    None
}

fn command_scope(spec: &SettingSpec, mode: ManagementMode) -> DpmScope {
    if mode == ManagementMode::WorkProfile {
        DpmScope::Profile
    } else {
        match spec.scope {
            Scope::Profile => DpmScope::Profile,
            Scope::Device | Scope::Both => DpmScope::Device,
        }
    }
}

/// Asks the server an enrollment URL names which tenant its token enrolls into.
/// The token travels only in the query; error messages leave it out.
async fn discover_token(server_url: &str, token: &str) -> Result<DiscoveryDocument, EngineError> {
    validate_https_origin(server_url)?;
    let encoded: String = url::form_urlencoded::byte_serialize(token.as_bytes()).collect();
    let label = format!(
        "{}{WELL_KNOWN_ENROLLMENT}",
        server_url.trim_end_matches('/')
    );
    fetch_discovery(&format!("{label}?token={encoded}"), &label)
        .await
        .map_err(|error| match error.code.as_str() {
            "http_404" => EngineError::new(
                "enrollment_not_found",
                format!("{server_url} doesn't recognise this enrollment link."),
            ),
            "http_409" => EngineError::new(
                "android_enrollment_disabled",
                format!(
                    "Android enrollment isn't turned on for this organisation at {server_url}."
                ),
            ),
            _ => error,
        })
}

/// Fetches and checks a discovery document. `label` names the request in
/// error messages.
async fn fetch_discovery(url: &str, label: &str) -> Result<DiscoveryDocument, EngineError> {
    let response = http::send(HttpRequest::get(url.to_owned()))
        .await
        .map_err(|error| {
            EngineError::new(
                error.code,
                format!("The discovery request to {label} failed: {}", error.message),
            )
        })?;
    if !response.is_success() {
        return Err(EngineError::new(
            response.error_code(),
            format!(
                "The discovery request to {label} returned HTTP {}.",
                response.status
            ),
        ));
    }
    let document: DiscoveryDocument = response.json().map_err(|error| {
        EngineError::new(
            error.code,
            format!(
                "The discovery response from {label} was invalid: {}",
                error.message
            ),
        )
    })?;
    if document.server_key_id.trim().is_empty() {
        return Err(EngineError::new(
            "invalid_discovery",
            "The discovery response did not contain a server key id.",
        ));
    }
    envelope::decode_public_key_spki_b64(&document.server_public_key_spki_b64).map_err(
        |error| {
            EngineError::new(
                "invalid_discovery",
                format!("The discovery response contained an invalid server key: {error}"),
            )
        },
    )?;
    validate_https_origin(&document.server_url)?;
    let session = url::Url::parse(&document.enrollment_session_url).map_err(|error| {
        EngineError::new(
            "invalid_discovery",
            format!("The discovery response contained an invalid enrollment session URL: {error}"),
        )
    })?;
    if session.scheme() != "https" {
        return Err(EngineError::new(
            "invalid_discovery",
            format!(
                "The discovery response contained a non-HTTPS enrollment session URL: {}",
                document.enrollment_session_url
            ),
        ));
    }
    Ok(document)
}

fn validate_https_origin(value: &str) -> Result<(), EngineError> {
    let url = url::Url::parse(value)
        .map_err(|error| EngineError::new("invalid_url", error.to_string()))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err(EngineError::new(
            "invalid_url",
            "server origin must be an https origin",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(EngineError::new(
            "invalid_url",
            "server origin must not contain credentials",
        ));
    }
    Ok(())
}

async fn http_post_json<Req: Serialize, Resp: DeserializeOwned>(
    url: &str,
    body: &Req,
) -> Result<Resp, EngineError> {
    let bytes = serde_json::to_vec(body)?;
    let response = http::send(HttpRequest::post_json(url, &bytes))
        .await
        .map_err(|error| {
            EngineError::new(
                error.code,
                format!("Request to {url} failed: {}", error.message),
            )
        })?;
    if !response.is_success() {
        return Err(response_error(&response, &response.body));
    }
    response.json()
}

fn response_error(response: &http::HttpResponse, body: &[u8]) -> EngineError {
    let parsed = serde_json::from_slice::<serde_json::Value>(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|value| value.get("code"))
        .and_then(|value| value.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| response.error_code());
    let detail = parsed
        .as_ref()
        .and_then(|value| value.get("detail"))
        .and_then(|value| value.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("HTTP {}", response.status));
    EngineError::new(code, detail)
}
