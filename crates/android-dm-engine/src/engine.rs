use crate::crypto::{
    b64_encode, build_csr, certs_from_pem, pkce_pair, random_token, retry_backoff_seconds,
    spki_pin, verify_cert_spki_pin,
};
use crate::error::EngineError;
use crate::http::{self, HttpRequest, RootTrust};
use crate::model::{
    DeclarationSnapshot, DeclarationStatusSnapshot, DiscoverySnapshot, EnrollmentProgress, Intent,
    OsEvent, ProvisioningExtras, Snapshot,
};
use crate::platform::{
    DpmCommand, DpmReleaseCommand, DpmScope, GoogleAdapterRequest, GoogleAdapterResult, KeyBacking,
    ManagementRole, NetworkState, Notification, PackageInstallRequest, PackageInstallResult,
    PackageProvider, Platform, ScheduledWork,
};
use crate::store::Store;
use android_dm_declarations::{
    Declaration, DeclarationState, DeclarationStatus, Manifest, StatusReport, evaluate_declarations,
};
use android_dm_policy::conditions::{FactConstraint, Predicate};
use android_dm_policy::registry::SettingKind;
use android_dm_policy::{
    Conditions, DeviceFacts, ManagementMode, Scope, SettingSpec, SettingValue, setting,
};
use android_dm_protocol::{
    CertificateId, Command, CommandAck, CommandId, CommandOutcome, ConfirmCertificateRequest,
    ConfirmCertificateResponse, DeviceId, DiscoveryDocument, EnrollLink, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentSessionId, EnrollmentStartRequest,
    EnrollmentStartResponse, MDM_PREFIX, ManifestChange as WireManifestChange,
    RenewCertificateRequest, RenewCertificateResponse, SyncRequest, SyncResponse,
    UnenrollReportRequest, UnenrollResponse, UserUnenrollRequest, WELL_KNOWN_ENROLLMENT,
    parse_enroll_callback, parse_enroll_uri,
};
use mttx_domain::{Email, Sha256, TenantId, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
const DEFAULT_SYNC_INTERVAL_MINUTES: u32 = 60;
const RENEWAL_NUMERATOR: i64 = 2;
const RENEWAL_DENOMINATOR: i64 = 3;
const USER_UNENROLL_DISABLED_SETTING: &str = "management.userUnenrollDisabled";
fn err(code: impl Into<String>, message: impl Into<String>) -> EngineError {
    EngineError::new(code, message)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceActionCommand {
    Restart,
    Lock,
}
fn user_unenroll_allowed(management_values: &BTreeMap<String, SettingValue>) -> bool {
    !matches!(
        management_values.get(USER_UNENROLL_DISABLED_SETTING),
        Some(SettingValue::Bool(true))
    )
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct EnrollmentState {
    pub device_id: DeviceId,
    pub tenant_id: TenantId,
    pub tenant_name: Option<String>,
    pub mode: ManagementMode,
    pub certificate_id: CertificateId,
    pub key_alias: String,
    pub backing: KeyBacking,
    pub certificate_chain_pem: String,
    pub root_ca_pem: String,
    pub server_url: String,
    pub renewal_url: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PendingCertificate {
    pub certificate_id: CertificateId,
    pub key_alias: String,
    pub backing: KeyBacking,
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct LedgerEntry {
    pub value: SettingValue,
    pub scope: DpmScope,
    pub declaration_id: Option<String>,
    pub declaration_token: Option<String>,
    pub applied: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PendingEnrollment {
    pub flow: String,
    pub mode: ManagementMode,
    pub key_alias: String,
    pub backing: KeyBacking,
    pub pkce_verifier: String,
    pub state: String,
    pub session_id: EnrollmentSessionId,
    pub server_url: String,
    pub enrollment_session_url: String,
    pub ca_pin: Option<String>,
    pub root_ca_pem: Option<String>,
    pub code: Option<String>,
    pub authorization_url: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub discovery: Option<DiscoveryDocument>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct PersistedState {
    pub enrollment: Option<EnrollmentState>,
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
    pub pending_enrollment: Option<PendingEnrollment>,
    pub discovery: Option<DiscoveryDocument>,
    pub last_sync_at: Option<Timestamp>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_detail: Option<String>,
    pub pending_command_acks: Vec<CommandAck>,
    pub pending_command: Option<Command>,
    pub key_counter: u64,
    pub next_command_id: u64,
    pub pending_certificate: Option<PendingCertificate>,
    pub certificate_retry_attempts: u32,
    pub next_renewal_attempt_at: Option<Timestamp>,
}
impl PersistedState {
    fn clear_runtime(&mut self) {
        self.manifest = None;
        self.declarations.clear();
        self.status_report = None;
        self.reported_status_token = None;
        self.desired.clear();
        self.ledger.clear();
        self.management_values.clear();
        self.management_max_sync_interval = None;
        self.last_error = None;
        self.last_error_detail = None;
        self.pending_command_acks.clear();
        self.pending_command = None;
        self.certificate_retry_attempts = 0;
        self.next_renewal_attempt_at = None;
    }
    fn status_payload(&self) -> Option<Vec<DeclarationStatus>> {
        let report = self.status_report.as_ref()?;
        (self.force_status_report || self.reported_status_token.as_ref() != Some(&report.token))
            .then(|| report.statuses.clone())
    }
    fn sync_request(
        &self,
        statuses: Option<Vec<DeclarationStatus>>,
        command_acks: Vec<CommandAck>,
    ) -> SyncRequest {
        SyncRequest {
            manifest_token: self.manifest.as_ref().map(|m| m.token.clone()),
            status_token: self.status_report.as_ref().map(|r| r.token.clone()),
            statuses,
            facts: self.facts.clone(),
            command_acks,
        }
    }
    fn activate(&mut self, enrollment: EnrollmentState) {
        self.enrollment = Some(enrollment);
        self.pending_enrollment = None;
        self.pending_certificate = None;
        self.clear_runtime();
        self.force_status_report = true;
    }
    fn clear_local(&mut self) -> Vec<String> {
        let mut aliases = Vec::new();
        if let Some(enrollment) = self.enrollment.take() {
            aliases.push(enrollment.key_alias);
        }
        if let Some(pending) = self.pending_certificate.take() {
            aliases.push(pending.key_alias);
        }
        if let Some(pending) = self.pending_enrollment.take() {
            aliases.push(pending.key_alias);
        }
        self.clear_runtime();
        self.force_status_report = false;
        self.discovery = None;
        self.last_sync_at = None;
        aliases
    }
}
struct Inner {
    platform: Arc<dyn Platform>,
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
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}
impl Engine {
    pub fn new(data_dir: PathBuf, platform: Arc<dyn Platform>) -> Result<Self, EngineError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("android-dm-engine")
            .build()
            .map_err(|error| err("runtime", error.to_string()))?;
        let store = Store::open(&data_dir.join("android-dm.sqlite"))?;
        let state = match store.load_state()? {
            Some(json) => {
                let mut parsed: PersistedState = serde_json::from_str(&json).map_err(|error| {
                    err(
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
    fn record_result<T>(&self, result: Result<T, EngineError>) -> Result<T, EngineError> {
        if let Err(error) = &result {
            let _ = self.inner.set_last_error(Some(error));
        }
        result
    }
    pub fn start(&self) -> Result<(), EngineError> {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.inner.stop_requested.store(false, Ordering::SeqCst);
        let result = self.inner.runtime.block_on(async {
            self.inner.refresh_facts().await?;
            self.inner.reconcile(true).await?;
            self.inner.schedule_current().await;
            Ok::<(), EngineError>(())
        });
        let result = self.record_result(result);
        self.ensure_sse();
        result
    }
    pub fn stop(&self) -> Result<(), EngineError> {
        self.inner.started.store(false, Ordering::SeqCst);
        self.inner.stop_requested.store(true, Ordering::SeqCst);
        self.inner.stop_notify.notify_waiters();
        self.stop_sse();
        Ok(())
    }
    pub fn snapshot(&self) -> Snapshot {
        self.inner.snapshot()
    }
    pub fn submit_intent(&self, intent: Intent) -> Snapshot {
        let result = self
            .inner
            .runtime
            .block_on(self.inner.handle_intent(intent));
        let _ = self.record_result(result);
        self.ensure_sse();
        self.snapshot()
    }
    pub fn on_event(&self, event: OsEvent) -> Snapshot {
        let trigger_sync = matches!(
            &event,
            OsEvent::BootCompleted | OsEvent::NetworkChanged | OsEvent::PeriodicTick
        );
        let result = self
            .inner
            .runtime
            .block_on(self.inner.handle_os_event(event));
        let _ = self.record_result(result);
        if trigger_sync {
            self.spawn_background_sync();
        }
        self.ensure_sse();
        self.snapshot()
    }
    pub fn google_adapter(&self, request: GoogleAdapterRequest) -> GoogleAdapterResult {
        self.inner
            .runtime
            .block_on(self.inner.call_google_adapter(request))
    }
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
            .map(|state| state.enrollment.is_some())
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
                    .map(|state| state.enrollment.is_some())
                    .unwrap_or(false)
            {
                let _ = inner.sync_now().await;
            }
        });
    }
}
impl Inner {
    fn fail<T>(&self, error: EngineError) -> Result<T, EngineError> {
        self.set_last_error(Some(&error))?;
        Err(error)
    }
    async fn post_enrollment<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        enrollment: &EnrollmentState,
        origin: &str,
        path: &str,
        body: &Req,
    ) -> Result<Resp, EngineError> {
        http_post_json(
            self,
            &join_mdm(origin, path),
            enrollment_root(enrollment)?,
            enrollment_identity(enrollment),
            body,
        )
        .await
    }
    fn set_ledger(&self, key: &str, entry: Option<LedgerEntry>) -> Result<(), EngineError> {
        self.update_state(|state| match entry {
            Some(entry) => {
                state.ledger.insert(key.to_owned(), entry);
            }
            None => {
                state.ledger.remove(key);
            }
        })
    }
    async fn schedule_periodic(&self, interval_minutes: u32) {
        let _ = self
            .platform
            .schedule(&ScheduledWork::PeriodicSync { interval_minutes })
            .await;
    }
    async fn schedule_renewal(&self, enrollment: &EnrollmentState) {
        let _ = self
            .platform
            .schedule(&ScheduledWork::CertificateRenewal {
                at: renewal_time(enrollment.issued_at, enrollment.expires_at),
            })
            .await;
    }
    async fn notify_text(&self, text: String, ongoing: bool) {
        let _ = self
            .platform
            .notify(&Notification {
                id: "mattrax".to_owned(),
                title: "Mattrax".to_owned(),
                text,
                ongoing,
            })
            .await;
    }
    fn renewal_fail<T>(&self, error: EngineError) -> Result<T, EngineError> {
        self.record_renewal_failure(&error)?;
        Err(error)
    }
    async fn abandon_pending(&self, alias: &str) {
        let _ = self.platform.keystore_delete(alias).await;
        let _ = self.update_state(|state| state.pending_enrollment = None);
    }
    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, PersistedState>, EngineError> {
        self.state
            .lock()
            .map_err(|_| err("state_poisoned", "engine state lock poisoned"))
    }
    fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, Store>, EngineError> {
        self.store
            .lock()
            .map_err(|_| err("storage_poisoned", "engine store lock poisoned"))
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
        self.lock_store()?.save_manifest_state(&json, &rows)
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
        self.update_state(|state| (state.last_error, state.last_error_detail) = (code, detail))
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
        let enrollment = state.enrollment.as_ref();
        let desired = state
            .desired
            .iter()
            .map(DeclarationSnapshot::from)
            .collect::<Vec<_>>();
        let declarations = state
            .status_report
            .as_ref()
            .map_or_else(Vec::new, |report| {
                report
                    .statuses
                    .iter()
                    .map(DeclarationStatusSnapshot::from)
                    .collect()
            });
        let enrollment_in_progress =
            state
                .pending_enrollment
                .as_ref()
                .map(|pending| EnrollmentProgress {
                    flow: pending.flow.clone(),
                    mode: pending.mode,
                    session_id: pending.session_id.to_string(),
                    authorization_url: pending.authorization_url.clone(),
                    status: if pending.authorization_url.is_some() {
                        "awaiting_authorization".to_owned()
                    } else {
                        "starting".to_owned()
                    },
                });
        Snapshot {
            enrolled: enrollment.is_some(),
            server_url: enrollment.map(|value| value.server_url.clone()),
            tenant_name: enrollment
                .and_then(|value| value.tenant_name.clone())
                .or_else(|| state.discovery.as_ref().map(|doc| doc.tenant_name.clone())),
            tenant_id: enrollment.map(|value| value.tenant_id.to_string()),
            device_id: enrollment.map(|value| value.device_id.to_string()),
            mode: enrollment.map(|value| value.mode),
            last_sync_at: state.last_sync_at,
            last_error: state.last_error.clone(),
            last_error_detail: state.last_error_detail.clone(),
            sync_in_progress: self.sync_in_progress.load(Ordering::SeqCst),
            user_unenroll_allowed: user_unenroll_allowed(&state.management_values),
            desired,
            declarations,
            certificate: enrollment.map(|value| crate::model::CertificateSnapshot {
                alias: value.key_alias.clone(),
                backing: value.backing.as_str().to_owned(),
                expires_at: value.expires_at,
            }),
            discovery: state.discovery.as_ref().map(DiscoverySnapshot::from),
            enrollment_in_progress,
        }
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
                let enrolled = self.state_clone()?.enrollment.is_some();
                if !enrolled {
                    return Err(err("not_enrolled", "device is not enrolled"));
                }
                self.sync_now().await
            }
            Intent::Unenroll => self.user_unenroll().await,
            Intent::EnrollUri { uri } => self.handle_enroll_uri(&uri).await,
            Intent::EnrollProvisioning { extras } => self.handle_provisioning(extras).await,
            Intent::EnrollEmail { email, mode } => self.start_email_enrollment(&email, mode).await,
            Intent::EnrollCallback { uri } => self.handle_enroll_callback(&uri).await,
            Intent::ScreenOpened => Ok(()),
        }
    }
    async fn handle_os_event(&self, event: OsEvent) -> Result<(), EngineError> {
        let force = matches!(event, OsEvent::BootCompleted);
        let renew = matches!(event, OsEvent::CertificateTick);
        self.refresh_facts().await?;
        self.reconcile(force).await?;
        if renew {
            self.maybe_renew_certificate().await
        } else {
            Ok(())
        }
    }
    async fn schedule_current(&self) {
        let Ok(state) = self.state_clone() else {
            return;
        };
        let interval = state
            .management_max_sync_interval
            .unwrap_or(DEFAULT_SYNC_INTERVAL_MINUTES);
        self.schedule_periodic(interval).await;
        if let Some(enrollment) = &state.enrollment {
            self.schedule_renewal(enrollment).await;
        }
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
            let Some(enrollment) = state.enrollment.clone() else {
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
            let _ = self.sync_now().await;
            if !self
                .lock_state()
                .map(|state| state.enrollment.is_some())
                .unwrap_or(false)
            {
                break;
            }
            let Ok(root) = enrollment_root(&enrollment) else {
                break;
            };
            let identity = enrollment_identity(&enrollment);
            let url = join_mdm(&enrollment.server_url, "/events");
            if let Ok(mut connection) =
                http::open_sse(Arc::clone(&self.platform), root, identity, url).await
            {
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
                        Ok(Ok(Some(_data))) => {
                            let _ = self.sync_now().await;
                        }
                        Ok(Ok(None)) | Ok(Err(_)) => break,
                        Err(_) => {
                            break;
                        }
                    }
                }
            }
            if self.stop_requested.load(Ordering::SeqCst) {
                break;
            }
            let wait = retry_backoff_seconds(backoff_attempt).clamp(1, 300) as u64;
            backoff_attempt = backoff_attempt.saturating_add(1);
            if self.wait_or_stop(Duration::from_secs(wait)).await {
                break;
            }
        }
        self.sse_running.store(false, Ordering::SeqCst);
    }
    async fn wait_or_stop(&self, duration: Duration) -> bool {
        tokio::select! {
            _ = tokio::time::sleep(duration) => self.stop_requested.load(Ordering::SeqCst),
            _ = self.stop_notify.notified() => true,
        }
    }
    async fn send_sync(
        &self,
        request: SyncRequest,
        sent_ids: Vec<CommandId>,
        sent_status: Option<Sha256>,
        full: bool,
    ) -> Result<SyncResponse, EngineError> {
        let state = self.state_clone()?;
        let enrollment = state
            .enrollment
            .clone()
            .ok_or_else(|| err("not_enrolled", "This device is not enrolled."))?;
        let response: SyncResponse = self
            .post_enrollment(&enrollment, &enrollment.server_url, "/sync", &request)
            .await?;
        self.update_state(|state| {
            state
                .pending_command_acks
                .retain(|ack| !sent_ids.contains(&ack.id));
            if let Some(token) = &sent_status
                && response.status_ack == *token
            {
                state.reported_status_token = Some(token.clone());
                if !full {
                    state.force_status_report = response.request_status;
                }
            }
            if full {
                state.force_status_report = response.request_status;
                state.last_sync_at = Some(Timestamp::now());
                state.last_error = None;
                state.last_error_detail = None;
            }
        })?;
        Ok(response)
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
        if self.state_clone()?.enrollment.is_none() {
            return self.fail(err("not_enrolled", "This device is not enrolled."));
        }
        if !self.platform.network_state().await?.online {
            return self.fail(err("offline", "The device has no network connection."));
        }
        self.refresh_facts().await?;
        let (request, sent_ids, sent_status) = {
            let state = self.lock_state()?;
            let request =
                state.sync_request(state.status_payload(), state.pending_command_acks.clone());
            (
                request,
                state
                    .pending_command_acks
                    .iter()
                    .map(|ack| ack.id.clone())
                    .collect::<Vec<_>>(),
                state
                    .status_report
                    .as_ref()
                    .map(|report| report.token.clone()),
            )
        };
        let response = match self.send_sync(request, sent_ids, sent_status, true).await {
            Ok(response) => response,
            Err(error) => return self.fail(error),
        };
        if let WireManifestChange::Changed {
            manifest,
            declarations,
        } = &response.manifest
        {
            let state = self.state_clone()?;
            let incoming: BTreeMap<(String, String), Declaration> = declarations
                .iter()
                .map(|d| {
                    (
                        (d.id().to_string(), d.token().as_hex().to_owned()),
                        d.clone(),
                    )
                })
                .collect();
            let mut new_cache = BTreeMap::new();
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
                    return self.fail(err(
                        "missing_declaration",
                        format!("manifest referenced missing declaration {}", reference.id),
                    ));
                };
                new_cache.insert(reference.id.to_string(), declaration);
            }
            self.update_state(|current| {
                current.manifest = Some(manifest.clone());
                current.declarations = new_cache;
            })?;
        }
        let (sync_commands, device_commands): (Vec<&Command>, Vec<&Command>) = response
            .commands
            .iter()
            .partition(|command| matches!(command, Command::Sync { .. }));
        if let Some(command) = device_commands.first() {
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
        let result = self.reconcile(!sync_commands.is_empty()).await;
        if !sync_commands.is_empty() {
            self.finish_sync_commands(&sync_commands, result.as_ref().err())
                .await;
        }
        if let Err(error) = &result {
            self.set_last_error(Some(error))?;
            return result;
        }
        if let Err(error) = self.maybe_renew_certificate().await {
            let _ = self.set_last_error(Some(&error));
        }
        Ok(())
    }
    async fn reconcile(&self, force_reapply: bool) -> Result<(), EngineError> {
        if force_reapply {
            self.update_state(|state| {
                state
                    .ledger
                    .values_mut()
                    .for_each(|entry| entry.applied = false);
            })?;
        }
        let state = self.state_clone()?;
        let facts = state.facts.clone();
        let mode = facts
            .management_mode
            .or_else(|| state.enrollment.as_ref().map(|value| value.mode))
            .unwrap_or(ManagementMode::DeviceOwner);
        let sdk = facts.sdk_int.unwrap_or(0);
        let declarations_list: Vec<Declaration> = state.declarations.values().cloned().collect();
        let mut outcome = evaluate_manifest(&declarations_list, &facts, mode, sdk);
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
        let desired_statuses = outcome.desired.clone();
        self.update_state(|state| state.desired = desired_statuses)?;
        let mut failed = BTreeMap::new();
        self.reconcile_settings(&outcome, mode, sdk, &mut failed)
            .await?;
        let final_statuses = finalize_statuses(&outcome, &state.declarations, &failed);
        let report = StatusReport::new(final_statuses);
        self.update_state(|state| state.status_report = Some(report))?;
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
        for (key, entry) in &previous_ledger {
            if key.starts_with("management.") || outcome.merged.contains_key(key) {
                continue;
            }
            if !setting(key).is_some_and(|spec| spec.releasable) {
                self.set_ledger(key, None)?;
                continue;
            }
            let command = DpmReleaseCommand {
                command_id: self.next_command_id()?,
                scope: entry.scope,
                setting: key.clone(),
                restore: None,
            };
            match self.platform.dpm_release(&command).await {
                Ok(result) if result.ok => self.set_ledger(key, None)?,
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
        let removed: Vec<String> = state
            .management_values
            .keys()
            .filter(|key| !outcome.merged.contains_key(*key))
            .cloned()
            .collect();
        for key in removed {
            if key == "management.maximumSyncIntervalMinutes" {
                self.schedule_periodic(DEFAULT_SYNC_INTERVAL_MINUTES).await;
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
                    .apply_management_setting(key, value, &state.enrollment)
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
            if previous_ledger
                .get(key)
                .is_some_and(|entry| entry.applied && entry.value == *value && entry.scope == scope)
            {
                continue;
            }
            let command_id = self.next_command_id()?;
            self.set_ledger(
                key,
                Some(LedgerEntry {
                    value: value.clone(),
                    scope,
                    declaration_id: declaration_id.clone(),
                    declaration_token: declaration_token.clone(),
                    applied: false,
                }),
            )?;
            let command = DpmCommand {
                command_id,
                scope,
                setting: key.clone(),
                value: value.to_json(),
                disruptive: spec.disruptive,
            };
            match self.platform.dpm_apply(&command).await {
                Ok(result) if result.ok => {
                    self.update_state(|state| {
                        if let Some(entry) = state.ledger.get_mut(key) {
                            entry.applied = true;
                        }
                    })?;
                }
                Ok(result) => {
                    failed.insert(
                        key.clone(),
                        result.code.unwrap_or_else(|| "apply_failed".to_owned()),
                    );
                    self.set_ledger(key, previous_ledger.get(key).cloned())?;
                }
                Err(error) => {
                    failed.insert(key.clone(), error.code);
                    self.set_ledger(key, previous_ledger.get(key).cloned())?;
                }
            }
        }
        Ok(())
    }
    async fn apply_management_setting(
        &self,
        key: &str,
        value: &SettingValue,
        enrollment: &Option<EnrollmentState>,
    ) -> Result<(), String> {
        match (key, value) {
            ("management.maximumSyncIntervalMinutes", SettingValue::UInt(minutes)) => {
                let interval = (*minutes).clamp(1, 10_080) as u32;
                self.platform
                    .schedule(&ScheduledWork::PeriodicSync {
                        interval_minutes: interval,
                    })
                    .await
                    .map_err(|error| error.code)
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
        let link =
            parse_enroll_uri(raw).map_err(|error| err("invalid_enroll_uri", error.to_string()))?;
        match link {
            EnrollLink::Setup => Ok(()),
            EnrollLink::Token {
                server,
                ca_pin,
                token,
                mode,
            } => self.enroll_token(server, ca_pin, token, mode).await,
            EnrollLink::Email { email, mode } => {
                self.start_email_enrollment(email.as_str(), mode).await
            }
        }
    }
    async fn handle_provisioning(&self, extras: ProvisioningExtras) -> Result<(), EngineError> {
        if let Some(uri) = extras.uri.as_deref().filter(|uri| !uri.trim().is_empty()) {
            return self.handle_enroll_uri(uri).await;
        }
        let server = extras
            .server
            .ok_or_else(|| err("invalid_provisioning_extras", "missing server"))?;
        let token = extras
            .token
            .ok_or_else(|| err("invalid_provisioning_extras", "missing token"))?;
        let ca = extras
            .ca
            .ok_or_else(|| err("invalid_provisioning_extras", "missing ca pin"))?;
        let mode = extras
            .mode
            .ok_or_else(|| err("invalid_provisioning_extras", "missing mode"))?;
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("v", "1")
            .append_pair("server", &server)
            .append_pair("ca", &ca)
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
    async fn enroll_token(
        &self,
        server: String,
        ca_pin: String,
        token: String,
        mode: ManagementMode,
    ) -> Result<(), EngineError> {
        let result = self.enroll_token_inner(server, ca_pin, token, mode).await;
        if result.is_err() {
            self.cleanup_pending_enrollment().await;
        }
        result
    }
    async fn enroll_token_inner(
        &self,
        server: String,
        ca_pin: String,
        token: String,
        mode: ManagementMode,
    ) -> Result<(), EngineError> {
        self.check_role(mode).await?;
        self.ensure_online().await?;
        let captured = Arc::new(Mutex::new(None));
        let root = RootTrust::BootstrapPin {
            pin: ca_pin.clone(),
            captured: Arc::clone(&captured),
        };
        let start_url = join_mdm(&server, "/enroll/sessions");
        let pending = self
            .begin_session(
                "token",
                mode,
                server.clone(),
                start_url,
                root.clone(),
                Some(ca_pin.clone()),
                None,
                None,
                Some(token),
                None,
            )
            .await?;
        let code = pending.code.clone().ok_or_else(|| {
            err(
                "enrollment_failed",
                "server did not return a token-flow authorization code",
            )
        })?;
        self.complete_enrollment(&pending, &server, root, code)
            .await
    }
    async fn complete_enrollment(
        &self,
        pending: &PendingEnrollment,
        server_url: &str,
        root: RootTrust,
        code: String,
    ) -> Result<(), EngineError> {
        let complete_url = join_mdm(
            server_url,
            &format!("/enroll/sessions/{}/complete", pending.session_id),
        );
        let request = EnrollmentCompleteRequest {
            code,
            pkce_verifier: pending.pkce_verifier.clone(),
        };
        let response: EnrollmentCompleteResponse =
            http_post_json(self, &complete_url, root, None, &request).await?;
        self.finish_enrollment(pending, response).await
    }
    async fn start_email_enrollment(
        &self,
        email_text: &str,
        requested_mode: Option<ManagementMode>,
    ) -> Result<(), EngineError> {
        let result = self
            .start_email_enrollment_inner(email_text, requested_mode)
            .await;
        if result.is_err() {
            self.cleanup_pending_enrollment().await;
        }
        result
    }
    async fn start_email_enrollment_inner(
        &self,
        email_text: &str,
        requested_mode: Option<ManagementMode>,
    ) -> Result<(), EngineError> {
        let email =
            Email::parse(email_text).map_err(|error| err("invalid_email", error.to_string()))?;
        let domain = email
            .as_str()
            .split_once('@')
            .map(|(_, domain)| domain.to_ascii_lowercase())
            .ok_or_else(|| err("invalid_email", "The email address has no domain part."))?;
        self.ensure_online().await?;
        let discovery = self.fetch_discovery(&domain).await?;
        self.update_state(|state| state.discovery = Some(discovery.clone()))?;
        let role = self.platform.management_role().await?;
        let mode = match requested_mode {
            Some(mode) if discovery.supported_modes.contains(&mode) => mode,
            Some(mode) => {
                return Err(err(
                    "mode_not_supported",
                    format!(
                        "The organisation does not support the {} management mode (supported: {}).",
                        mode.as_str(),
                        supported_modes(&discovery.supported_modes)
                    ),
                ));
            }
            None => role
                .mode()
                .filter(|mode| discovery.supported_modes.contains(mode))
                .or_else(|| {
                    (discovery.supported_modes.len() == 1).then(|| discovery.supported_modes[0])
                })
                .ok_or_else(|| {
                    err(
                        "mode_required",
                        format!(
                            "A management mode must be selected (supported: {}).",
                            supported_modes(&discovery.supported_modes)
                        ),
                    )
                })?,
        };
        self.check_role(mode).await?;
        let root_der = first_cert_der(
            &discovery.root_ca_pem,
            format!("The discovery document for {domain} did not contain a root CA certificate."),
        )?;
        let root = RootTrust::Pinned(root_der);
        let pending = self
            .begin_session(
                "email",
                mode,
                discovery.server_url.clone(),
                discovery.enrollment_session_url.clone(),
                root,
                Some(discovery.root_ca_spki_sha256.clone()),
                Some(discovery.root_ca_pem.clone()),
                Some(discovery.clone()),
                None,
                Some(email),
            )
            .await?;
        if pending.authorization_url.is_none() {
            return Err(err(
                "enrollment_failed",
                "server did not return an authorization URL",
            ));
        }
        self.update_state(|state| (state.last_error, state.last_error_detail) = (None, None))?;
        Ok(())
    }
    async fn fetch_discovery(&self, domain: &str) -> Result<DiscoveryDocument, EngineError> {
        let lookup = format!("androidenrollment.{domain}");
        let no_record = || {
            err(
                "discovery_not_found",
                format!("No DNS record was found for {lookup}."),
            )
        };
        let records = self.platform.dns_lookup(&lookup).await.map_err(|error| {
            if error.code == "dns_not_found" {
                no_record()
            } else {
                err(
                    error.code,
                    format!("DNS lookup for {lookup} failed: {}", error.message),
                )
            }
        })?;
        let target = records
            .iter()
            .map(|record| record.trim().trim_end_matches('.').to_owned())
            .find(|record| !record.is_empty())
            .ok_or_else(no_record)?;
        if target.contains('/')
            || target.contains('?')
            || target.contains('#')
            || target.chars().any(char::is_whitespace)
        {
            return Err(err(
                "discovery_not_found",
                format!("The DNS record for {lookup} is not a valid host name: {target}."),
            ));
        }
        let encoded: String = url::form_urlencoded::byte_serialize(domain.as_bytes()).collect();
        let url = format!("https://{target}{WELL_KNOWN_ENROLLMENT}?domain={encoded}");
        let response = http::send(
            Arc::clone(&self.platform),
            RootTrust::Public,
            None,
            HttpRequest::get(url),
        )
        .await
        .map_err(|error| {
            err(
                error.code,
                format!(
                    "The discovery request to https://{target}{WELL_KNOWN_ENROLLMENT} failed: {}",
                    error.message
                ),
            )
        })?;
        let endpoint = format!("https://{target}{WELL_KNOWN_ENROLLMENT}");
        if !response.is_success() {
            return Err(err(
                response.error_code(),
                format!(
                    "The discovery request to {endpoint} returned HTTP {}.",
                    response.status
                ),
            ));
        }
        let mut document: DiscoveryDocument = response.json().map_err(|error| {
            err(
                error.code,
                format!(
                    "The discovery response from {endpoint} was invalid: {}",
                    error.message
                ),
            )
        })?;
        document.domain = document.domain.to_ascii_lowercase();
        if document.domain != domain {
            return Err(err(
                "discovery_domain_mismatch",
                format!(
                    "The discovery response described domain '{}' instead of '{domain}'.",
                    document.domain
                ),
            ));
        }
        verify_cert_spki_pin(&document.root_ca_pem, &document.root_ca_spki_sha256)?;
        validate_https_origin(&document.server_url)?;
        validate_https_origin(&document.renewal_url)?;
        let session = url::Url::parse(&document.enrollment_session_url).map_err(|error| {
            err(
                "invalid_discovery",
                format!(
                    "The discovery response contained an invalid enrollment session URL: {error}"
                ),
            )
        })?;
        if session.scheme() != "https" {
            return Err(err(
                "invalid_discovery",
                format!(
                    "The discovery response contained a non-HTTPS enrollment session URL: {}",
                    document.enrollment_session_url
                ),
            ));
        }
        Ok(document)
    }
    async fn handle_enroll_callback(&self, raw: &str) -> Result<(), EngineError> {
        let callback = parse_enroll_callback(raw)
            .map_err(|error| err("invalid_enroll_callback", error.to_string()))?;
        let pending = self
            .state_clone()?
            .pending_enrollment
            .ok_or_else(|| err("no_enrollment_in_progress", "no enrollment is in progress"))?;
        if pending.flow != "email" {
            return Err(err(
                "no_enrollment_in_progress",
                "no browser enrollment is in progress",
            ));
        }
        if callback.session != pending.session_id.as_str() {
            return Err(err(
                "enrollment_session_mismatch",
                "callback does not match the enrollment session",
            ));
        }
        if callback.state != pending.state {
            self.cleanup_pending_enrollment().await;
            return Err(err(
                "enrollment_state_mismatch",
                "callback state does not match the enrollment session",
            ));
        }
        if pending
            .expires_at
            .is_some_and(|expires_at| expires_at <= Timestamp::now())
        {
            self.cleanup_pending_enrollment().await;
            return Err(err("enrollment_expired", "enrollment session has expired"));
        }
        let code = match callback.outcome {
            Ok(code) => code,
            Err(_) => {
                self.cleanup_pending_enrollment().await;
                return Err(err(
                    "enrollment_denied",
                    "enrollment authorization was denied",
                ));
            }
        };
        let result = self.complete_email_enrollment(&pending, code).await;
        if result.is_err() {
            self.cleanup_pending_enrollment().await;
        }
        result
    }
    async fn complete_email_enrollment(
        &self,
        pending: &PendingEnrollment,
        code: String,
    ) -> Result<(), EngineError> {
        let root_pem = pending
            .root_ca_pem
            .as_deref()
            .ok_or_else(|| err("invalid_enrollment", "missing root CA"))?;
        let root = RootTrust::Pinned(first_cert_der(root_pem, "missing root CA")?);
        self.complete_enrollment(pending, &pending.server_url, root, code)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn begin_session(
        &self,
        flow: &str,
        mode: ManagementMode,
        server_url: String,
        enrollment_session_url: String,
        root: RootTrust,
        ca_pin: Option<String>,
        root_ca_pem: Option<String>,
        discovery: Option<DiscoveryDocument>,
        token: Option<String>,
        email: Option<Email>,
    ) -> Result<PendingEnrollment, EngineError> {
        let (alias, generated) = self.generate_key(true).await?;
        let csr_der =
            match build_csr(self.platform.as_ref(), &alias, &generated.public_key_spki).await {
                Ok(csr) => csr,
                Err(error) => {
                    let _ = self.platform.keystore_delete(&alias).await;
                    return Err(error);
                }
            };
        let (pkce_verifier, pkce_challenge) = pkce_pair();
        let state_value = random_token(16);
        let public_key_pin = spki_pin(&generated.public_key_spki);
        let request = EnrollmentStartRequest {
            mode,
            csr_der_b64: b64_encode(&csr_der),
            csr_public_key_sha256: public_key_pin,
            pkce_challenge,
            state: state_value.clone(),
            token,
            email,
        };
        let mut pending = PendingEnrollment {
            flow: flow.to_owned(),
            mode,
            key_alias: alias.clone(),
            backing: generated.backing,
            pkce_verifier,
            state: state_value.clone(),
            session_id: EnrollmentSessionId::new("pending"),
            server_url,
            enrollment_session_url: enrollment_session_url.clone(),
            ca_pin,
            root_ca_pem,
            code: None,
            authorization_url: None,
            expires_at: None,
            discovery,
        };
        self.update_state(|state| state.pending_enrollment = Some(pending.clone()))?;
        let response: EnrollmentStartResponse =
            match http_post_json(self, &enrollment_session_url, root, None, &request).await {
                Ok(response) => response,
                Err(error) => {
                    self.abandon_pending(&alias).await;
                    return Err(error);
                }
            };
        if response.state != state_value {
            self.abandon_pending(&alias).await;
            return Err(err(
                "enrollment_state_mismatch",
                "server returned a different enrollment state",
            ));
        }
        pending.session_id = response.session_id;
        pending.code = response.code;
        pending.authorization_url = response.authorization_url;
        pending.expires_at = Some(response.expires_at);
        self.update_state(|state| state.pending_enrollment = Some(pending.clone()))?;
        Ok(pending)
    }
    async fn finish_enrollment(
        &self,
        pending: &PendingEnrollment,
        response: EnrollmentCompleteResponse,
    ) -> Result<(), EngineError> {
        let expected_pin = pending.ca_pin.clone().or_else(|| {
            pending
                .discovery
                .as_ref()
                .map(|discovery| discovery.root_ca_spki_sha256.clone())
        });
        if let Some(pin) = expected_pin {
            verify_cert_spki_pin(&response.root_ca_pem, &pin)?;
        }
        if let Some(discovery) = &pending.discovery {
            if discovery.tenant_id != response.tenant_id {
                return Err(err(
                    "tenant_mismatch",
                    "server returned a different tenant than discovery",
                ));
            }
            verify_cert_spki_pin(&response.root_ca_pem, &discovery.root_ca_spki_sha256)?;
        }
        if response.mode != pending.mode {
            return Err(err(
                "mode_mismatch",
                "server returned a different management mode",
            ));
        }
        let _ = certs_from_pem(&response.certificate_chain_pem)?;
        let enrollment = EnrollmentState {
            device_id: response.device_id,
            tenant_id: response.tenant_id,
            tenant_name: pending
                .discovery
                .as_ref()
                .map(|discovery| discovery.tenant_name.clone()),
            mode: response.mode,
            certificate_id: response.certificate_id,
            key_alias: pending.key_alias.clone(),
            backing: pending.backing,
            certificate_chain_pem: response.certificate_chain_pem,
            root_ca_pem: response.root_ca_pem,
            server_url: response.server_url,
            renewal_url: response.renewal_url,
            issued_at: response.issued_at,
            expires_at: response.expires_at,
        };
        self.update_state(|state| state.activate(enrollment.clone()))?;
        self.schedule_periodic(DEFAULT_SYNC_INTERVAL_MINUTES).await;
        self.schedule_renewal(&enrollment).await;
        self.notify_text(
            format!(
                "Managed by {}",
                enrollment
                    .tenant_name
                    .clone()
                    .unwrap_or_else(|| "Mattrax".to_owned())
            ),
            true,
        )
        .await;
        let _ = self.sync_now().await;
        Ok(())
    }
    async fn cleanup_pending_enrollment(&self) {
        let pending = self
            .update_state(|state| state.pending_enrollment.take())
            .ok()
            .flatten();
        if let Some(pending) = pending {
            let _ = self.platform.keystore_delete(&pending.key_alias).await;
        }
    }
    async fn check_role(&self, mode: ManagementMode) -> Result<(), EngineError> {
        let role = self.platform.management_role().await?;
        match role.mode() {
            Some(actual) if actual == mode => Ok(()),
            Some(actual) => Err(err(
                "management_role_mismatch",
                format!(
                    "Android granted the {} management role, but {} was requested.",
                    actual.as_str(),
                    mode.as_str()
                ),
            )),
            None => Err(err(
                "management_role_required",
                format!(
                    "The app is not a device owner or profile owner (requested mode: {}).",
                    mode.as_str()
                ),
            )),
        }
    }
    async fn ensure_online(&self) -> Result<(), EngineError> {
        let network = self.platform.network_state().await?;
        if network.online {
            Ok(())
        } else {
            Err(err("offline", "The device has no network connection."))
        }
    }
    async fn generate_key(
        &self,
        prefer_strongbox: bool,
    ) -> Result<(String, crate::platform::GeneratedKey), EngineError> {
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
        let _ = self.send_acks(vec![ack], false).await;
    }
    async fn execute_server_unenroll(&self, command: &Command) {
        self.acknowledge_command(command, CommandOutcome::Received, None)
            .await;
        self.decommission("server_command").await;
    }
    async fn decommission(&self, reason: &str) {
        let _ = self.release_all_settings().await;
        self.report_unenroll(reason).await;
        self.clear_local_and_delete_keys().await;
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
        self.acknowledge_command(command, CommandOutcome::Received, None)
            .await;
        self.decommission("server_command_factory_reset").await;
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
        if let Ok(state) = self.state_clone()
            && let Some(enrollment) = &state.enrollment
        {
            let report = UnenrollReportRequest {
                reason: Some(reason.to_owned()),
            };
            let _: Result<UnenrollResponse, EngineError> = self
                .post_enrollment(
                    enrollment,
                    &enrollment.server_url,
                    "/unenroll/report",
                    &report,
                )
                .await;
        }
    }
    async fn clear_local_and_delete_keys(&self) {
        let key_aliases = self.clear_local_enrollment().await;
        for alias in key_aliases {
            let _ = self.platform.keystore_delete(&alias).await;
        }
    }
    async fn notify_unmanaged(&self) {
        self.notify_text("No longer managed".to_owned(), false)
            .await;
    }
    async fn user_unenroll(&self) -> Result<(), EngineError> {
        let state = self.state_clone()?;
        if !user_unenroll_allowed(&state.management_values) {
            return Err(err(
                "user_unenroll_disabled",
                "your administrator has disabled user-initiated unenroll",
            ));
        }
        if let Some(enrollment) = &state.enrollment {
            let request = UserUnenrollRequest {
                reason: Some("user".to_owned()),
            };
            let _: Result<UnenrollResponse, EngineError> = self
                .post_enrollment(
                    enrollment,
                    &enrollment.server_url,
                    "/unenroll/request",
                    &request,
                )
                .await;
        }
        let _ = self.release_all_settings().await;
        self.clear_local_and_delete_keys().await;
        self.notify_unmanaged().await;
        Ok(())
    }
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
    async fn send_acks(
        &self,
        acks: Vec<CommandAck>,
        include_statuses: bool,
    ) -> Result<(), EngineError> {
        let state = self.state_clone()?;
        if state.enrollment.is_none() {
            return Ok(());
        }
        let request = state.sync_request(
            include_statuses.then(|| state.status_payload()).flatten(),
            acks.clone(),
        );
        let sent_status = request.statuses.as_ref().and(request.status_token.clone());
        let ids = acks.into_iter().map(|ack| ack.id).collect();
        self.send_sync(request, ids, sent_status, false).await?;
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
                restore: None,
            };
            let _ = self.platform.dpm_release(&command).await;
            let _ = self.set_ledger(&setting_key, None);
        }
        Ok(())
    }
    async fn clear_local_enrollment(&self) -> Vec<String> {
        self.update_state(|state| state.clear_local())
            .unwrap_or_default()
    }
    async fn maybe_renew_certificate(&self) -> Result<(), EngineError> {
        let state = self.state_clone()?;
        let Some(enrollment) = state.enrollment.clone() else {
            return Ok(());
        };
        let now = Timestamp::now();
        if let Some(pending) = state.pending_certificate.clone() {
            if state.next_renewal_attempt_at.is_some_and(|next| now < next) {
                return Ok(());
            }
            return self.confirm_pending_certificate(&enrollment, pending).await;
        }
        let renewal_at = renewal_time(enrollment.issued_at, enrollment.expires_at);
        if now < renewal_at {
            return Ok(());
        }
        if state.next_renewal_attempt_at.is_some_and(|next| now < next) {
            return Ok(());
        }
        let online = self.platform.network_state().await?.online;
        if !online {
            return Err(err("offline", "network is offline"));
        }
        let (new_alias, generated) = match self.generate_key(true).await {
            Ok(value) => value,
            Err(error) => return self.renewal_fail(error),
        };
        let csr_der = match build_csr(
            self.platform.as_ref(),
            &new_alias,
            &generated.public_key_spki,
        )
        .await
        {
            Ok(csr) => csr,
            Err(error) => {
                let _ = self.platform.keystore_delete(&new_alias).await;
                return self.renewal_fail(error);
            }
        };
        let request = RenewCertificateRequest {
            csr_der_b64: b64_encode(&csr_der),
            csr_public_key_sha256: spki_pin(&generated.public_key_spki),
            current_certificate_id: Some(enrollment.certificate_id.clone()),
        };
        let response: RenewCertificateResponse = match self
            .post_enrollment(
                &enrollment,
                &enrollment.renewal_url,
                "/certificates/renew",
                &request,
            )
            .await
        {
            Ok(response) => response,
            Err(error) => {
                let _ = self.platform.keystore_delete(&new_alias).await;
                return self.renewal_fail(error);
            }
        };
        let pending = PendingCertificate {
            certificate_id: response.certificate_id,
            key_alias: new_alias.clone(),
            backing: generated.backing,
            certificate_chain_pem: response.certificate_chain_pem,
            issued_at: response.issued_at,
            expires_at: response.expires_at,
        };
        self.update_state(|state| {
            state.pending_certificate = Some(pending.clone());
            state.next_renewal_attempt_at = None;
        })?;
        self.confirm_pending_certificate(&enrollment, pending).await
    }
    async fn confirm_pending_certificate(
        &self,
        enrollment: &EnrollmentState,
        pending: PendingCertificate,
    ) -> Result<(), EngineError> {
        let root = enrollment_root(enrollment)?;
        let identity = Some((
            pending.key_alias.clone(),
            pending.certificate_chain_pem.clone(),
        ));
        let url = join_mdm(&enrollment.server_url, "/certificates/confirm");
        let request = ConfirmCertificateRequest {
            certificate_id: pending.certificate_id.clone(),
        };
        let response: ConfirmCertificateResponse =
            match http_post_json(self, &url, root, identity, &request).await {
                Ok(response) => response,
                Err(error) => return self.renewal_fail(error),
            };
        let old_alias = enrollment.key_alias.clone();
        let new_enrollment = EnrollmentState {
            certificate_id: response.certificate_id,
            key_alias: pending.key_alias.clone(),
            backing: pending.backing,
            certificate_chain_pem: pending.certificate_chain_pem.clone(),
            issued_at: pending.issued_at,
            expires_at: pending.expires_at,
            ..enrollment.clone()
        };
        self.update_state(|state| {
            (state.enrollment, state.pending_certificate) = (Some(new_enrollment.clone()), None);
            (
                state.certificate_retry_attempts,
                state.next_renewal_attempt_at,
            ) = (0, None);
        })?;
        let _ = self.platform.keystore_delete(&old_alias).await;
        self.schedule_renewal(&new_enrollment).await;
        Ok(())
    }
    fn record_renewal_failure(&self, error: &EngineError) -> Result<(), EngineError> {
        self.update_state(|state| {
            state.certificate_retry_attempts = state.certificate_retry_attempts.saturating_add(1);
            let seconds = retry_backoff_seconds(state.certificate_retry_attempts);
            state.next_renewal_attempt_at = Some(Timestamp::now().add_seconds(seconds));
            state.last_error = Some(error.code.clone());
            state.last_error_detail =
                Some(error.message.clone()).filter(|message| !message.is_empty());
        })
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
        match self.platform.install_package(&request).await {
            Ok(result) => result,
            Err(error) => PackageInstallResult::failure(error.code, error.message),
        }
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
    let mut unsupported_reasons = BTreeMap::new();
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
        let rejected = filtered.iter().find_map(|declaration| {
            if !matches!(
                declaration,
                Declaration::Configuration { .. } | Declaration::Management { .. }
            ) {
                return None;
            }
            let active = status_by_id
                .get(declaration.id().as_str())
                .is_some_and(|status| matches!(status.state, DeclarationState::Active));
            if !active {
                return None;
            }
            device_support(declaration, facts, mode, sdk_int)
                .err()
                .map(|reason| (declaration.id().to_string(), reason))
        });
        let Some((id, reason)) = rejected else {
            break;
        };
        unsupported_reasons.insert(id.clone(), reason);
        filtered.retain(|declaration| declaration.id().as_str() != id);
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
        let state = if let Some(reason) = unsupported_reasons.get(&id) {
            DeclarationState::Unsupported {
                reason: reason.clone(),
            }
        } else if let Some(status) = eval_statuses.get(&id) {
            statuses.insert(id, status.clone());
            continue;
        } else if matches!(declaration, Declaration::Configuration { .. }) {
            let reason = declarations.iter().find_map(|other| {
                let Declaration::Activation { targets, .. } = other else {
                    return None;
                };
                if !targets.contains(declaration.id()) {
                    return None;
                }
                match eval_statuses
                    .get(other.id().as_str())
                    .map(|status| &status.state)
                {
                    Some(DeclarationState::Unsupported { reason }) => Some(reason.clone()),
                    _ => unsupported_reasons.get(other.id().as_str()).cloned(),
                }
            });
            match reason {
                Some(reason) => DeclarationState::Unsupported { reason },
                None => DeclarationState::Inactive,
            }
        } else {
            DeclarationState::Inactive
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
        let Some(settings) = declaration_settings(declaration) else {
            continue;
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
    let desired = statuses.values().cloned().collect();
    EvaluationOutcome {
        statuses,
        desired,
        merged,
        source_map,
    }
}
fn declaration_settings(declaration: &Declaration) -> Option<&BTreeMap<String, SettingValue>> {
    match declaration {
        Declaration::Configuration { settings, .. } | Declaration::Management { settings, .. } => {
            Some(settings)
        }
        Declaration::Activation { .. } => None,
    }
}
fn finalize_statuses(
    outcome: &EvaluationOutcome,
    declarations: &BTreeMap<String, Declaration>,
    failed: &BTreeMap<String, String>,
) -> Vec<DeclarationStatus> {
    let mut statuses = outcome.statuses.clone();
    for declaration in declarations.values() {
        let Some(status) = statuses.get_mut(declaration.id().as_str()) else {
            continue;
        };
        if let DeclarationState::Active = status.state
            && let Some(settings) = declaration_settings(declaration)
        {
            if let Some(code) = settings.keys().find_map(|key| failed.get(key)) {
                status.state = DeclarationState::Failed { code: code.clone() };
            } else if !settings.is_empty() {
                status.state = DeclarationState::Applied;
            }
        }
    }
    statuses.into_values().collect()
}
fn validate_declaration(declaration: &Declaration) -> Result<(), String> {
    let conditions = match declaration {
        Declaration::Activation { conditions, .. } => conditions.as_ref(),
        Declaration::Management { conditions, .. } => conditions.as_ref(),
        Declaration::Configuration { .. } => None,
    };
    if let Some(conditions) = conditions
        && let Some(reason) = unsupported_condition(conditions)
    {
        return Err(reason);
    }
    let Some(settings) = declaration_settings(declaration) else {
        return Ok(());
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
    let Some(settings) = declaration_settings(declaration) else {
        return Ok(());
    };
    for key in settings.keys() {
        let spec = setting(key).ok_or_else(|| format!("unknown_setting:{key}"))?;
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
fn supported_modes(modes: &[ManagementMode]) -> String {
    modes
        .iter()
        .map(|mode| mode.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
fn renewal_time(issued_at: Timestamp, expires_at: Timestamp) -> Timestamp {
    let lifetime = expires_at
        .unix_timestamp()
        .saturating_sub(issued_at.unix_timestamp());
    if lifetime <= 0 {
        return issued_at;
    }
    let offset = lifetime * RENEWAL_NUMERATOR / RENEWAL_DENOMINATOR;
    issued_at.add_seconds(offset)
}
fn first_cert_der(pem: &str, missing: impl Into<String>) -> Result<Vec<u8>, EngineError> {
    certs_from_pem(pem)?
        .into_iter()
        .next()
        .ok_or_else(|| err("invalid_root_ca", missing.into()))
}
fn enrollment_root(enrollment: &EnrollmentState) -> Result<RootTrust, EngineError> {
    Ok(RootTrust::Pinned(first_cert_der(
        &enrollment.root_ca_pem,
        "enrollment has no root CA",
    )?))
}
fn join_mdm(origin: &str, path: &str) -> String {
    let base = origin.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if base.ends_with(MDM_PREFIX) {
        format!("{base}/{path}")
    } else {
        format!("{base}{MDM_PREFIX}/{path}")
    }
}
fn validate_https_origin(value: &str) -> Result<(), EngineError> {
    let url = url::Url::parse(value).map_err(|error| err("invalid_url", error.to_string()))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err(err("invalid_url", "server origin must be an https origin"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(err(
            "invalid_url",
            "server origin must not contain credentials",
        ));
    }
    Ok(())
}
fn enrollment_identity(enrollment: &EnrollmentState) -> Option<(String, String)> {
    Some((
        enrollment.key_alias.clone(),
        enrollment.certificate_chain_pem.clone(),
    ))
}

async fn http_post_json<Req: Serialize, Resp: DeserializeOwned>(
    inner: &Inner,
    url: &str,
    root: RootTrust,
    identity: Option<(String, String)>,
    body: &Req,
) -> Result<Resp, EngineError> {
    let bytes = serde_json::to_vec(body)?;
    let response = http::send(
        Arc::clone(&inner.platform),
        root,
        identity,
        HttpRequest::post_json(url, &bytes),
    )
    .await
    .map_err(|error| {
        err(
            error.code,
            format!("Request to {url} failed: {}", error.message),
        )
    })?;
    if !response.is_success() {
        return Err(err(
            response.error_code(),
            format!("Request to {url} returned HTTP {}.", response.status),
        ));
    }
    response.json()
}
