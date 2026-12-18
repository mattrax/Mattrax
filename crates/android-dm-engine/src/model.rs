use android_dm_declarations::{DeclarationState, DeclarationStatus};
use android_dm_policy::ManagementMode;
use android_dm_protocol::DiscoveryDocument;
use mttx_domain::Timestamp;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub enrolled: bool,
    pub server_url: Option<String>,
    pub tenant_name: Option<String>,
    pub tenant_id: Option<String>,
    pub device_id: Option<String>,
    pub mode: Option<ManagementMode>,
    pub last_sync_at: Option<Timestamp>,
    pub last_error: Option<String>,
    pub last_error_detail: Option<String>,
    pub sync_in_progress: bool,
    pub user_unenroll_allowed: bool,
    pub desired: Vec<DeclarationSnapshot>,
    pub declarations: Vec<DeclarationStatusSnapshot>,
    pub certificate: Option<CertificateSnapshot>,
    pub discovery: Option<DiscoverySnapshot>,
    pub enrollment_in_progress: Option<EnrollmentProgress>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            enrolled: false,
            server_url: None,
            tenant_name: None,
            tenant_id: None,
            device_id: None,
            mode: None,
            last_sync_at: None,
            last_error: None,
            last_error_detail: None,
            sync_in_progress: false,
            user_unenroll_allowed: true,
            desired: Vec::new(),
            declarations: Vec::new(),
            certificate: None,
            discovery: None,
            enrollment_in_progress: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationSnapshot {
    pub id: String,
    pub token: String,
    pub state: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationStatusSnapshot {
    pub id: String,
    pub token: String,
    pub state: String,
    pub error: Option<String>,
}
impl From<&DeclarationStatus> for DeclarationSnapshot {
    fn from(status: &DeclarationStatus) -> Self {
        let (state, _) = state_parts(&status.state);
        Self {
            id: status.id.to_string(),
            token: status.token.as_hex().to_owned(),
            state: state.to_owned(),
        }
    }
}
impl From<&DeclarationStatus> for DeclarationStatusSnapshot {
    fn from(status: &DeclarationStatus) -> Self {
        let (state, error) = state_parts(&status.state);
        Self {
            id: status.id.to_string(),
            token: status.token.as_hex().to_owned(),
            state: state.to_owned(),
            error,
        }
    }
}
pub fn state_parts(state: &DeclarationState) -> (&'static str, Option<String>) {
    match state {
        DeclarationState::Inactive => ("inactive", None),
        DeclarationState::Active => ("active", None),
        DeclarationState::Applied => ("applied", None),
        DeclarationState::Failed { code } => ("failed", Some(code.clone())),
        DeclarationState::Unsupported { reason } => ("unsupported", Some(reason.clone())),
        DeclarationState::Released => ("released", None),
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificateSnapshot {
    pub alias: String,
    pub backing: String,
    pub expires_at: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverySnapshot {
    pub tenant_id: String,
    pub tenant_name: String,
    pub domain: String,
    pub server_url: String,
    pub renewal_url: String,
    pub root_ca_spki_sha256: String,
    pub supported_modes: Vec<ManagementMode>,
    pub enrollment_session_url: String,
}
impl From<&DiscoveryDocument> for DiscoverySnapshot {
    fn from(document: &DiscoveryDocument) -> Self {
        Self {
            tenant_id: document.tenant_id.to_string(),
            tenant_name: document.tenant_name.clone(),
            domain: document.domain.clone(),
            server_url: document.server_url.clone(),
            renewal_url: document.renewal_url.clone(),
            root_ca_spki_sha256: document.root_ca_spki_sha256.clone(),
            supported_modes: document.supported_modes.clone(),
            enrollment_session_url: document.enrollment_session_url.clone(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentProgress {
    pub flow: String,
    pub mode: ManagementMode,
    pub session_id: String,
    pub authorization_url: Option<String>,
    pub status: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Intent {
    SyncNow,
    Unenroll,
    EnrollUri {
        uri: String,
    },
    EnrollProvisioning {
        #[serde(default)]
        extras: ProvisioningExtras,
    },
    EnrollEmail {
        email: String,
        #[serde(default)]
        mode: Option<ManagementMode>,
    },
    EnrollCallback {
        uri: String,
    },
    ScreenOpened,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisioningExtras {
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub ca: Option<String>,
    #[serde(default)]
    pub mode: Option<ManagementMode>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OsEvent {
    BootCompleted,
    NetworkChanged,
    PackageChanged { package: String },
    ProfileChanged,
    PeriodicTick,
    CertificateTick,
}
