use android_dm_policy::ManagementMode;
use mttx_domain::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Mutex;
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedKey {
    pub public_key_spki: Vec<u8>,
    pub backing: KeyBacking,
}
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DpmScope {
    Device,
    Profile,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DpmCommand {
    pub command_id: String,
    pub scope: DpmScope,
    pub setting: String,
    pub value: Value,
    pub disruptive: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DpmReleaseCommand {
    pub command_id: String,
    pub scope: DpmScope,
    pub setting: String,
    pub restore: Option<Value>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct DpmResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<Value>,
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
            code: None,
            message: None,
        }
    }
    pub fn failure(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            observed: None,
            code: Some(code.into()),
            message: Some(message.into()),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduledWork {
    PeriodicSync { interval_minutes: u32 },
    CertificateRenewal { at: Timestamp },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub id: String,
    pub title: String,
    pub text: String,
    pub ongoing: bool,
}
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
    pub ca_pin: Option<String>,
}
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageProvider {
    ManagedGooglePlay,
    SelfHostedApk,
}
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
#[derive(Default)]
struct FakeState {
    keys: BTreeMap<String, FakeKey>,
    applied: BTreeMap<(DpmScope, String), Value>,
    operations: Vec<String>,
    apply_log: Vec<(DpmScope, String, Value)>,
    scheduled: Vec<ScheduledWork>,
    dns: BTreeMap<String, Vec<String>>,
    role: ManagementRole,
    device_info: DeviceInfo,
    device_action_hook: Option<DeviceActionHook>,
}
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
        let role = ManagementRole::DeviceOwner;
        Self {
            state: Mutex::new(FakeState {
                role,
                device_info: DeviceInfo {
                    management_mode: role,
                    ..DeviceInfo::default()
                },
                ..FakeState::default()
            }),
        }
    }
    fn state(&self) -> Result<std::sync::MutexGuard<'_, FakeState>, PlatformError> {
        self.state
            .lock()
            .map_err(|_| PlatformError::new("fake_poisoned", "fake platform lock poisoned"))
    }
    fn with_state(&self, f: impl FnOnce(&mut FakeState)) {
        if let Ok(mut state) = self.state() {
            f(&mut state);
        }
    }
    fn read_state<R: Default>(&self, f: impl FnOnce(&FakeState) -> R) -> R {
        self.state().map(|state| f(&state)).unwrap_or_default()
    }
    fn record(
        &self,
        operation: impl Into<String>,
    ) -> Result<std::sync::MutexGuard<'_, FakeState>, PlatformError> {
        let mut state = self.state()?;
        state.operations.push(operation.into());
        Ok(state)
    }
    fn run_device_action(&self, action: &str) -> Result<(), PlatformError> {
        let hook = {
            let mut state = self.state()?;
            state.operations.push(format!("device_{action}"));
            state.device_action_hook.clone()
        };
        if let Some(hook) = hook {
            hook(action);
        }
        Ok(())
    }
    pub fn set_role(&self, role: ManagementRole) {
        self.with_state(|state| {
            state.role = role;
            state.device_info.management_mode = role;
        });
    }
    pub fn set_dns(&self, name: impl Into<String>, records: Vec<String>) {
        self.with_state(|state| {
            state.dns.insert(name.into(), records);
        });
    }
    pub fn set_device_action_hook(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        self.with_state(|state| state.device_action_hook = Some(std::sync::Arc::new(hook)));
    }
    pub fn applied_settings(&self) -> BTreeMap<String, Value> {
        self.read_state(|state| {
            state
                .applied
                .iter()
                .map(|((_, setting), value)| (setting.clone(), value.clone()))
                .collect()
        })
    }
    pub fn applied_in_scope(&self, scope: DpmScope, setting: &str) -> Option<Value> {
        self.state()
            .ok()?
            .applied
            .get(&(scope, setting.to_owned()))
            .cloned()
    }
    pub fn apply_log(&self) -> Vec<(DpmScope, String, Value)> {
        self.read_state(|state| state.apply_log.clone())
    }
    pub fn operations(&self) -> Vec<String> {
        self.read_state(|state| state.operations.clone())
    }
    pub fn scheduled(&self) -> Vec<ScheduledWork> {
        self.read_state(|state| state.scheduled.clone())
    }
    pub fn key_count(&self) -> usize {
        self.read_state(|state| state.keys.len())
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
        let has_strongbox = state.device_info.capabilities.contains("strongbox");
        let backing = if !prefer_strongbox {
            KeyBacking::Software
        } else if has_strongbox {
            KeyBacking::Strongbox
        } else {
            KeyBacking::Tee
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
        let mut state = self.record(format!("key_delete:{alias}"))?;
        state.keys.remove(alias);
        Ok(())
    }
    async fn dpm_apply(&self, command: &DpmCommand) -> Result<DpmResult, PlatformError> {
        let mut state = self.record(format!(
            "apply:{}:{}",
            scope_str(command.scope),
            command.setting
        ))?;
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
        let mut state = self.record(format!(
            "release:{}:{}",
            scope_str(command.scope),
            command.setting
        ))?;
        if command.scope == DpmScope::Device && state.role == ManagementRole::WorkProfile {
            return Ok(DpmResult::failure(
                "unsupported_scope",
                "device-scoped setting in work-profile mode",
            ));
        }
        state
            .applied
            .remove(&(command.scope, command.setting.clone()));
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
            ScheduledWork::CertificateRenewal { at } => {
                format!("schedule:certificate_renewal:{at}")
            }
        });
        Ok(())
    }
    async fn notify(&self, notification: &Notification) -> Result<(), PlatformError> {
        let _guard = self.record(format!("notify:{}", notification.id))?;
        Ok(())
    }
    async fn dns_lookup(&self, name: &str) -> Result<Vec<String>, PlatformError> {
        self.state()?
            .dns
            .get(name)
            .cloned()
            .ok_or_else(|| PlatformError::new("dns_not_found", format!("no records for {name}")))
    }
    async fn network_state(&self) -> Result<NetworkState, PlatformError> {
        Ok(NetworkState::default())
    }
    async fn start_provisioning(
        &self,
        request: &ProvisioningRequest,
    ) -> Result<ProvisioningResult, PlatformError> {
        let _guard = self.record(format!("provisioning:{}", request.action))?;
        Ok(ProvisioningResult::ok())
    }
    async fn google_adapter(
        &self,
        request: &GoogleAdapterRequest,
    ) -> Result<GoogleAdapterResult, PlatformError> {
        let _guard = self.record(format!("google_adapter:{}", request.action))?;
        Ok(GoogleAdapterResult::failure(
            "managed_google_play_unavailable",
            "Managed Google Play integration is not enabled",
        ))
    }
    async fn install_package(
        &self,
        request: &PackageInstallRequest,
    ) -> Result<PackageInstallResult, PlatformError> {
        let _guard = self.record(format!("install_package:{}", request.package))?;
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
