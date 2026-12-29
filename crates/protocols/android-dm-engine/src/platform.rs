//! The typed boundary between the Rust engine and the Android shell.
//!
//! The engine never calls Android APIs directly. Everything only Android can
//! do is described by [`Platform`]. The Android build implements it over JNI;
//! tests use [`FakePlatform`], an in-memory implementation.

#![expect(
    clippy::disallowed_types,
    reason = "FakePlatform is the in-memory test double; its std locks are never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::Mutex;

use android_dm_policy::ManagementMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A platform operation failed. `code` is a stable machine-readable reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformError {
    pub code: String,
    pub message: String,
}

impl PlatformError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PlatformError {}

/// Where a device key lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KeyBacking {
    Strongbox,
    Tee,
    #[default]
    Software,
}

impl KeyBacking {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strongbox => "strongbox",
            Self::Tee => "tee",
            Self::Software => "software",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "strongbox" => Some(Self::Strongbox),
            "tee" => Some(Self::Tee),
            "software" => Some(Self::Software),
            _ => None,
        }
    }
}

/// Signature algorithm requested from the Keystore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigningAlgorithm {
    Sha256WithEcdsa,
}

impl SigningAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha256WithEcdsa => "SHA256withECDSA",
        }
    }
}

/// A key generated in Android Keystore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedKey {
    /// DER SubjectPublicKeyInfo.
    pub public_key_spki: Vec<u8>,
    pub backing: KeyBacking,
}

/// The Android management role granted to the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ManagementRole {
    DeviceOwner,
    WorkProfile,
    #[default]
    None,
}

impl ManagementRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DeviceOwner => "device_owner",
            Self::WorkProfile => "work_profile",
            Self::None => "none",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "device_owner" => Some(Self::DeviceOwner),
            "work_profile" => Some(Self::WorkProfile),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn mode(self) -> Option<ManagementMode> {
        match self {
            Self::DeviceOwner => Some(ManagementMode::DeviceOwner),
            Self::WorkProfile => Some(ManagementMode::WorkProfile),
            Self::None => None,
        }
    }
}

/// Device facts reported by the shell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub sdk_int: u32,
    pub os_version: String,
    pub manufacturer: String,
    pub model: String,
    pub management_mode: ManagementRole,
    pub capabilities: BTreeSet<String>,
    #[serde(default)]
    pub key_backing: KeyBacking,
}

impl Default for DeviceInfo {
    fn default() -> Self {
        Self {
            sdk_int: 34,
            os_version: "14".to_owned(),
            manufacturer: "Google".to_owned(),
            model: "Pixel 8".to_owned(),
            management_mode: ManagementRole::DeviceOwner,
            capabilities: [
                "play_services",
                "play_store",
                "strongbox",
                "package_installer",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            key_backing: KeyBacking::Strongbox,
        }
    }
}

/// The DPM scope targeted by a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DpmScope {
    Device,
    Profile,
}

/// A typed DPM apply command, serialised exactly as `dpmApply` expects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DpmCommand {
    pub command_id: String,
    pub scope: DpmScope,
    pub setting: String,
    pub value: Value,
    pub disruptive: bool,
    /// What the value this apply replaces changed, so the platform can undo it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Value>,
}

/// A typed DPM release command, serialised exactly as `dpmRelease` expects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DpmReleaseCommand {
    pub command_id: String,
    pub scope: DpmScope,
    pub setting: String,
    /// What the apply changed, as the platform reported it in
    /// [`DpmResult::effect`]. The platform undoes exactly that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Value>,
}

/// The result reported by the DPM adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct DpmResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<Value>,
    /// What this apply changed, kept in the agent's ledger for release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl DpmResult {
    pub fn ok(observed: Option<Value>) -> Self {
        Self {
            ok: true,
            observed,
            effect: None,
            code: None,
            message: None,
        }
    }

    pub fn failure(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            observed: None,
            effect: None,
            code: Some(code.into()),
            message: Some(message.into()),
        }
    }
}

/// Scheduled work handed to Android's scheduler.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduledWork {
    PeriodicSync { interval_minutes: u32 },
}

/// An ongoing or one-shot notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub id: String,
    pub title: String,
    pub text: String,
    pub ongoing: bool,
}

/// Current connectivity as reported by Android.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkState {
    pub online: bool,
    pub metered: bool,
}

impl Default for NetworkState {
    fn default() -> Self {
        Self {
            online: true,
            metered: false,
        }
    }
}

/// A provisioning hand-off request for the Android shell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisioningRequest {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ManagementMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_pin: Option<String>,
}

/// The provisioning hand-off result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisioningResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsupported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl ProvisioningResult {
    pub fn ok() -> Self {
        Self {
            ok: true,
            unsupported: false,
            reason: None,
            code: None,
        }
    }

    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            unsupported: true,
            reason: Some(reason.into()),
            code: None,
        }
    }
}

/// A request to the optional Google adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoogleAdapterRequest {
    pub action: String,
    #[serde(flatten)]
    pub arguments: BTreeMap<String, Value>,
}

impl GoogleAdapterRequest {
    pub fn new(action: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            arguments: BTreeMap::new(),
        }
    }

    pub fn with(mut self, key: impl Into<String>, value: Value) -> Self {
        self.arguments.insert(key.into(), value);
        self
    }
}

/// The optional Google adapter result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct GoogleAdapterResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl GoogleAdapterResult {
    pub fn failure(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: Some(code.into()),
            message: Some(message.into()),
            unsupported: None,
            extra: BTreeMap::new(),
        }
    }
}

/// How a software package should be installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageProvider {
    ManagedGooglePlay,
    SelfHostedApk,
}

/// A package installation request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackageInstallRequest {
    pub package: String,
    pub provider: PackageProvider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

/// The package installation result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct PackageInstallResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl PackageInstallResult {
    pub fn failure(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: Some(code.into()),
            message: Some(message.into()),
            unsupported: Some(true),
            extra: BTreeMap::new(),
        }
    }
}

/// Everything the Rust engine asks Android to do.
///
/// Implementations are short, generated-typed calls. They must never call
/// back into the engine.
#[async_trait::async_trait]
pub trait Platform: Send + Sync + 'static {
    async fn keystore_generate(
        &self,
        alias: &str,
        prefer_strongbox: bool,
    ) -> Result<GeneratedKey, PlatformError>;
    async fn keystore_sign(
        &self,
        alias: &str,
        data: &[u8],
        algorithm: SigningAlgorithm,
    ) -> Result<Vec<u8>, PlatformError>;
    async fn keystore_public_key(&self, alias: &str) -> Result<Vec<u8>, PlatformError>;
    async fn keystore_backing(&self, alias: &str) -> Result<KeyBacking, PlatformError>;
    async fn keystore_delete(&self, alias: &str) -> Result<(), PlatformError>;

    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError>;
    async fn dpm_release(&self, command: &DpmReleaseCommand) -> Result<DpmResult, PlatformError>;

    async fn management_role(&self) -> Result<ManagementRole, PlatformError>;
    async fn device_info(&self) -> Result<DeviceInfo, PlatformError>;

    async fn device_reboot(&self) -> Result<(), PlatformError>;
    async fn device_lock(&self) -> Result<(), PlatformError>;
    async fn device_wipe(&self) -> Result<(), PlatformError>;

    async fn schedule(&self, work: &ScheduledWork) -> Result<(), PlatformError>;
    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError>;
    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError>;
    async fn network_state(&self) -> Result<NetworkState, PlatformError>;

    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError>;

    async fn google_adapter(
        &self,
        request: &GoogleAdapterRequest,
    ) -> Result<GoogleAdapterResult, PlatformError>;

    async fn install_package(
        &self,
        request: &PackageInstallRequest,
    ) -> Result<PackageInstallResult, PlatformError>;
}

#[derive(Clone, Debug)]
struct FakeKey {
    signing_key: p256::ecdsa::SigningKey,
    public_key_spki: Vec<u8>,
    backing: KeyBacking,
}

type DeviceActionHook = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

struct FakeState {
    keys: BTreeMap<String, FakeKey>,
    applied: BTreeMap<(DpmScope, String), Value>,
    operations: Vec<String>,
    apply_log: Vec<(DpmScope, String, Value)>,
    release_log: Vec<(DpmScope, String)>,
    scheduled: Vec<ScheduledWork>,
    notifications: Vec<Notification>,
    dns: BTreeMap<String, Vec<String>>,
    network: NetworkState,
    role: ManagementRole,
    device_info: DeviceInfo,
    provisioning: VecDeque<ProvisioningResult>,
    google: VecDeque<GoogleAdapterResult>,
    installs: VecDeque<PackageInstallResult>,
    fail_settings: BTreeMap<String, (String, String)>,
    fail_device_actions: BTreeMap<String, String>,
    device_action_hook: Option<DeviceActionHook>,
    next_key_id: u64,
    default_backing: KeyBacking,
}

/// In-memory `Platform` used by engine tests.
pub struct FakePlatform {
    state: Mutex<FakeState>,
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePlatform {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(FakeState {
                keys: BTreeMap::new(),
                applied: BTreeMap::new(),
                operations: Vec::new(),
                apply_log: Vec::new(),
                release_log: Vec::new(),
                scheduled: Vec::new(),
                notifications: Vec::new(),
                dns: BTreeMap::new(),
                network: NetworkState::default(),
                role: ManagementRole::DeviceOwner,
                device_info: DeviceInfo::default(),
                provisioning: VecDeque::new(),
                google: VecDeque::new(),
                installs: VecDeque::new(),
                fail_settings: BTreeMap::new(),
                fail_device_actions: BTreeMap::new(),
                device_action_hook: None,
                next_key_id: 0,
                default_backing: KeyBacking::Strongbox,
            }),
        }
    }

    fn state(&self) -> Result<std::sync::MutexGuard<'_, FakeState>, PlatformError> {
        self.state
            .lock()
            .map_err(|_| PlatformError::new("fake_poisoned", "fake platform lock poisoned"))
    }

    fn run_device_action(&self, action: &str) -> Result<(), PlatformError> {
        let (hook, failure) = {
            let mut state = self.state()?;
            state.operations.push(format!("device_{action}"));
            (
                state.device_action_hook.clone(),
                state.fail_device_actions.get(action).cloned(),
            )
        };
        if let Some(hook) = hook {
            hook(action);
        }
        match failure {
            Some(code) => Err(PlatformError::new(code, "configured failure")),
            None => Ok(()),
        }
    }

    pub fn set_role(&self, role: ManagementRole) {
        if let Ok(mut state) = self.state() {
            state.role = role;
            state.device_info.management_mode = role;
        }
    }

    pub fn set_device_info(&self, info: DeviceInfo) {
        if let Ok(mut state) = self.state() {
            state.device_info = info;
            state.role = state.device_info.management_mode;
        }
    }

    pub fn set_capabilities<I, S>(&self, capabilities: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        if let Ok(mut state) = self.state() {
            state.device_info.capabilities = capabilities.into_iter().map(Into::into).collect();
        }
    }

    pub fn remove_capability(&self, capability: &str) {
        if let Ok(mut state) = self.state() {
            state.device_info.capabilities.remove(capability);
        }
    }

    pub fn add_capability(&self, capability: &str) {
        if let Ok(mut state) = self.state() {
            state.device_info.capabilities.insert(capability.to_owned());
        }
    }

    pub fn set_network_online(&self, online: bool) {
        if let Ok(mut state) = self.state() {
            state.network.online = online;
        }
    }

    pub fn set_network(&self, network: NetworkState) {
        if let Ok(mut state) = self.state() {
            state.network = network;
        }
    }

    pub fn set_default_backing(&self, backing: KeyBacking) {
        if let Ok(mut state) = self.state() {
            state.default_backing = backing;
            state.device_info.key_backing = backing;
        }
    }

    pub fn set_dns(&self, name: impl Into<String>, records: Vec<String>) {
        if let Ok(mut state) = self.state() {
            state.dns.insert(name.into(), records);
        }
    }

    pub fn fail_setting(&self, setting: impl Into<String>, code: impl Into<String>) {
        if let Ok(mut state) = self.state() {
            state.fail_settings.insert(
                setting.into(),
                (code.into(), "configured failure".to_owned()),
            );
        }
    }

    pub fn clear_failures(&self) {
        if let Ok(mut state) = self.state() {
            state.fail_settings.clear();
        }
    }

    pub fn fail_device_action(&self, action: &str, code: impl Into<String>) {
        if let Ok(mut state) = self.state() {
            state
                .fail_device_actions
                .insert(action.to_owned(), code.into());
        }
    }

    /// Observe a device action when the engine invokes it, outside the fake's
    /// lock so tests can inspect other state.
    pub fn set_device_action_hook(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        if let Ok(mut state) = self.state() {
            state.device_action_hook = Some(std::sync::Arc::new(hook));
        }
    }

    pub fn push_google_result(&self, result: GoogleAdapterResult) {
        if let Ok(mut state) = self.state() {
            state.google.push_back(result);
        }
    }

    pub fn push_install_result(&self, result: PackageInstallResult) {
        if let Ok(mut state) = self.state() {
            state.installs.push_back(result);
        }
    }

    pub fn push_provisioning_result(&self, result: ProvisioningResult) {
        if let Ok(mut state) = self.state() {
            state.provisioning.push_back(result);
        }
    }

    pub fn applied_settings(&self) -> BTreeMap<String, Value> {
        let Ok(state) = self.state() else {
            return BTreeMap::new();
        };
        let mut out = BTreeMap::new();
        for ((_, setting), value) in &state.applied {
            out.insert(setting.clone(), value.clone());
        }
        out
    }

    pub fn applied_in_scope(&self, scope: DpmScope, setting: &str) -> Option<Value> {
        let state = self.state().ok()?;
        state.applied.get(&(scope, setting.to_owned())).cloned()
    }

    pub fn applied_count(&self) -> usize {
        self.state().map(|state| state.applied.len()).unwrap_or(0)
    }

    pub fn release_log(&self) -> Vec<(DpmScope, String)> {
        self.state()
            .map(|state| state.release_log.clone())
            .unwrap_or_default()
    }

    pub fn apply_log(&self) -> Vec<(DpmScope, String, Value)> {
        self.state()
            .map(|state| state.apply_log.clone())
            .unwrap_or_default()
    }

    pub fn operations(&self) -> Vec<String> {
        self.state()
            .map(|state| state.operations.clone())
            .unwrap_or_default()
    }

    pub fn scheduled(&self) -> Vec<ScheduledWork> {
        self.state()
            .map(|state| state.scheduled.clone())
            .unwrap_or_default()
    }

    pub fn notifications(&self) -> Vec<Notification> {
        self.state()
            .map(|state| state.notifications.clone())
            .unwrap_or_default()
    }

    pub fn key_aliases(&self) -> Vec<String> {
        self.state()
            .map(|state| state.keys.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn key_count(&self) -> usize {
        self.state().map(|state| state.keys.len()).unwrap_or(0)
    }

    pub fn auto_backing(&self) -> KeyBacking {
        self.state()
            .map(|state| state.default_backing)
            .unwrap_or(KeyBacking::Software)
    }
}

#[async_trait::async_trait]
impl Platform for FakePlatform {
    async fn keystore_generate(
        &self,
        alias: &str,
        prefer_strongbox: bool,
    ) -> Result<GeneratedKey, PlatformError> {
        let mut state = self.state()?;
        let backing = if prefer_strongbox {
            if state.device_info.capabilities.contains("strongbox") {
                state.default_backing
            } else if state.default_backing == KeyBacking::Strongbox {
                KeyBacking::Tee
            } else {
                state.default_backing
            }
        } else {
            KeyBacking::Software
        };
        use p256::elliptic_curve::Generate as _;
        use p256::pkcs8::EncodePublicKey as _;
        let signing_key = p256::ecdsa::SigningKey::generate();
        let public_key_spki = signing_key
            .verifying_key()
            .to_public_key_der()
            .map_err(|error| PlatformError::new("key_encoding", error.to_string()))?
            .as_bytes()
            .to_vec();
        state.next_key_id += 1;
        state.keys.insert(
            alias.to_owned(),
            FakeKey {
                signing_key,
                public_key_spki: public_key_spki.clone(),
                backing,
            },
        );
        state.operations.push(format!("key_generate:{alias}"));
        Ok(GeneratedKey {
            public_key_spki,
            backing,
        })
    }

    async fn keystore_sign(
        &self,
        alias: &str,
        data: &[u8],
        algorithm: SigningAlgorithm,
    ) -> Result<Vec<u8>, PlatformError> {
        use p256::ecdsa::signature::Signer as _;

        if algorithm != SigningAlgorithm::Sha256WithEcdsa {
            return Err(PlatformError::new(
                "unsupported_algorithm",
                "fake platform supports SHA256withECDSA",
            ));
        }
        let state = self.state()?;
        let key = state
            .keys
            .get(alias)
            .ok_or_else(|| PlatformError::new("key_not_found", "key alias does not exist"))?;
        let signature: p256::ecdsa::Signature = key.signing_key.sign(data);
        Ok(signature.to_der().as_bytes().to_vec())
    }

    async fn keystore_public_key(&self, alias: &str) -> Result<Vec<u8>, PlatformError> {
        let state = self.state()?;
        state
            .keys
            .get(alias)
            .map(|key| key.public_key_spki.clone())
            .ok_or_else(|| PlatformError::new("key_not_found", "key alias does not exist"))
    }

    async fn keystore_backing(&self, alias: &str) -> Result<KeyBacking, PlatformError> {
        let state = self.state()?;
        state
            .keys
            .get(alias)
            .map(|key| key.backing)
            .ok_or_else(|| PlatformError::new("key_not_found", "key alias does not exist"))
    }

    async fn keystore_delete(&self, alias: &str) -> Result<(), PlatformError> {
        let mut state = self.state()?;
        state.keys.remove(alias);
        state.operations.push(format!("key_delete:{alias}"));
        Ok(())
    }

    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError> {
        let mut state = self.state()?;
        state.operations.push(format!(
            "apply:{}:{}",
            scope_str(command.scope),
            command.setting
        ));
        if command.scope == DpmScope::Device && state.role == ManagementRole::WorkProfile {
            return Ok(DpmResult::failure(
                "unsupported_scope",
                "device-scoped setting in work-profile mode",
            ));
        }
        if state.role == ManagementRole::None {
            return Ok(DpmResult::failure(
                "unsupported_management_role",
                "app is not a device or profile owner",
            ));
        }
        if let Some((code, message)) = state.fail_settings.get(&command.setting) {
            return Ok(DpmResult::failure(code.clone(), message.clone()));
        }
        state.applied.insert(
            (command.scope, command.setting.clone()),
            command.value.clone(),
        );
        state.apply_log.push((
            command.scope,
            command.setting.clone(),
            command.value.clone(),
        ));
        Ok(DpmResult::ok(Some(command.value.clone())))
    }

    async fn dpm_release(&self, command: &DpmReleaseCommand) -> Result<DpmResult, PlatformError> {
        let mut state = self.state()?;
        state.operations.push(format!(
            "release:{}:{}",
            scope_str(command.scope),
            command.setting
        ));
        if command.scope == DpmScope::Device && state.role == ManagementRole::WorkProfile {
            return Ok(DpmResult::failure(
                "unsupported_scope",
                "device-scoped setting in work-profile mode",
            ));
        }
        state
            .applied
            .remove(&(command.scope, command.setting.clone()));
        state
            .release_log
            .push((command.scope, command.setting.clone()));
        Ok(DpmResult::ok(None))
    }

    async fn management_role(&self) -> Result<ManagementRole, PlatformError> {
        Ok(self.state()?.role)
    }

    async fn device_info(&self) -> Result<DeviceInfo, PlatformError> {
        let state = self.state()?;
        let mut info = state.device_info.clone();
        info.management_mode = state.role;
        Ok(info)
    }

    async fn device_reboot(&self) -> Result<(), PlatformError> {
        self.run_device_action("reboot")
    }

    async fn device_lock(&self) -> Result<(), PlatformError> {
        self.run_device_action("lock")
    }

    async fn device_wipe(&self) -> Result<(), PlatformError> {
        self.run_device_action("wipe")
    }

    async fn schedule(&self, work: &ScheduledWork) -> Result<(), PlatformError> {
        let mut state = self.state()?;
        state.scheduled.push(work.clone());
        state.operations.push(match work {
            ScheduledWork::PeriodicSync { interval_minutes } => {
                format!("schedule:periodic_sync:{interval_minutes}")
            }
        });
        Ok(())
    }

    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError> {
        let mut state = self.state()?;
        state.notifications.push(notification.clone());
        state.operations.push(format!("notify:{}", notification.id));
        Ok(())
    }

    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError> {
        let state = self.state()?;
        state
            .dns
            .get(name)
            .cloned()
            .ok_or_else(|| PlatformError::new("dns_not_found", format!("no records for {name}")))
    }

    async fn network_state(&self) -> Result<NetworkState, PlatformError> {
        Ok(self.state()?.network.clone())
    }

    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError> {
        let mut state = self.state()?;
        state
            .operations
            .push(format!("provisioning:{}", request.action));
        Ok(state
            .provisioning
            .pop_front()
            .unwrap_or_else(ProvisioningResult::ok))
    }

    async fn google_adapter(
        &self,
        request: &GoogleAdapterRequest,
    ) -> Result<GoogleAdapterResult, PlatformError> {
        let mut state = self.state()?;
        state
            .operations
            .push(format!("google_adapter:{}", request.action));
        Ok(state.google.pop_front().unwrap_or_else(|| {
            GoogleAdapterResult::failure(
                "managed_google_play_unavailable",
                "Managed Google Play integration is not enabled",
            )
        }))
    }

    async fn install_package(
        &self,
        request: &PackageInstallRequest,
    ) -> Result<PackageInstallResult, PlatformError> {
        let mut state = self.state()?;
        state
            .operations
            .push(format!("install_package:{}", request.package));
        if let Some(result) = state.installs.pop_front() {
            return Ok(result);
        }
        Ok(match request.provider {
            PackageProvider::ManagedGooglePlay => PackageInstallResult::failure(
                "managed_google_play_unavailable",
                "Managed Google Play integration is not enabled",
            ),
            PackageProvider::SelfHostedApk => PackageInstallResult {
                ok: true,
                code: None,
                message: None,
                unsupported: None,
                extra: BTreeMap::new(),
            },
        })
    }
}

fn scope_str(scope: DpmScope) -> &'static str {
    match scope {
        DpmScope::Device => "device",
        DpmScope::Profile => "profile",
    }
}
