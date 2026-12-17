//! Public JSON snapshot, intent and OS event types shared with the UI.

use android_dm_declarations::{DeclarationState, DeclarationStatus};
use android_dm_policy::ManagementMode;
use android_dm_protocol::DiscoveryDocument;
use mttx_domain::Timestamp;
use serde::{Deserialize, Serialize};

/// The complete state the Compose UI renders. The UI keeps no other model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub enrolled: bool,
    pub server_url: Option<String>,
    pub tenant_name: Option<String>,
    pub tenant_id: Option<String>,
    pub device_id: Option<String>,
    pub mode: Option<ManagementMode>,
    pub last_sync_at: Option<Timestamp>,
    /// Stable machine-readable error code for the most recent failure.
    pub last_error: Option<String>,
    /// Technical context for the most recent failure, shown to IT administrators.
    pub last_error_detail: Option<String>,
    pub sync_in_progress: bool,
    pub user_unenroll_allowed: bool,
    /// Declarations the current manifest asks for, with their evaluated state.
    pub desired: Vec<DeclarationSnapshot>,
    /// Declarations with the state last reconciled onto the device.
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

/// A declaration entry in `desired`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationSnapshot {
    pub id: String,
    pub token: String,
    pub state: String,
}

/// A declaration entry in `declarations`. Failed and unsupported declarations
/// carry their stable error code or reason.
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

/// Certificate information for the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificateSnapshot {
    pub alias: String,
    pub backing: String,
    pub expires_at: Timestamp,
}

/// The tenant discovered during email enrollment. The root certificate is kept
/// private in engine state and is not exposed to the UI snapshot.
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

/// Progress of an in-flight email/WebView enrollment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentProgress {
    pub flow: String,
    pub mode: ManagementMode,
    pub session_id: String,
    pub authorization_url: Option<String>,
    pub status: String,
}

/// User and OS intents from Kotlin to Rust.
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

/// Extras supplied by Android provisioning (QR, zero-touch or managed Google
/// Play) or a `mattrax://enroll` URI.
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

/// OS events forwarded by Kotlin.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_json_matches_bridge_contract_keys() {
        let snapshot = Snapshot {
            enrolled: true,
            server_url: Some("https://mdm.example".into()),
            tenant_name: Some("Acme".into()),
            tenant_id: Some("tnt_example".into()),
            device_id: Some("dev_example".into()),
            mode: Some(ManagementMode::DeviceOwner),
            last_sync_at: Some(Timestamp::UNIX_EPOCH),
            sync_in_progress: false,
            user_unenroll_allowed: true,
            desired: vec![DeclarationSnapshot {
                id: "pol_1:configuration".into(),
                token: "abc".into(),
                state: "active".into(),
            }],
            declarations: vec![DeclarationStatusSnapshot {
                id: "pol_1:activation".into(),
                token: "def".into(),
                state: "applied".into(),
                error: None,
            }],
            certificate: Some(CertificateSnapshot {
                alias: "dev-key-1".into(),
                backing: "strongbox".into(),
                expires_at: Timestamp::UNIX_EPOCH,
            }),
            ..Snapshot::default()
        };
        let value = serde_json::to_value(&snapshot).expect("serializes");
        for key in [
            "enrolled",
            "server_url",
            "tenant_name",
            "tenant_id",
            "device_id",
            "mode",
            "last_sync_at",
            "last_error",
            "last_error_detail",
            "sync_in_progress",
            "user_unenroll_allowed",
            "desired",
            "declarations",
            "certificate",
            "discovery",
            "enrollment_in_progress",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
        assert_eq!(value["mode"], "device_owner");
        assert!(value["declarations"][0].get("error").is_some());
    }

    #[test]
    fn parses_documented_intents_and_events() {
        let intents = [
            r#"{"kind":"sync_now"}"#,
            r#"{"kind":"unenroll"}"#,
            r#"{"kind":"enroll_uri","uri":"mattrax://enroll"}"#,
            r#"{"kind":"enroll_provisioning","extras":{"server":"https://x","token":"t","ca":"abc","mode":"device_owner"}}"#,
            r#"{"kind":"enroll_email","email":"alice@example.com","mode":"work_profile"}"#,
            r#"{"kind":"enroll_callback","uri":"mattrax://enroll/callback?v=1&session=s&state=t&code=c"}"#,
            r#"{"kind":"screen_opened"}"#,
        ];
        for intent in intents {
            serde_json::from_str::<Intent>(intent).unwrap_or_else(|error| {
                panic!("could not parse {intent}: {error}");
            });
        }
        let events = [
            r#"{"kind":"boot_completed"}"#,
            r#"{"kind":"network_changed"}"#,
            r#"{"kind":"package_changed","package":"com.example"}"#,
            r#"{"kind":"profile_changed"}"#,
            r#"{"kind":"periodic_tick"}"#,
            r#"{"kind":"certificate_tick"}"#,
        ];
        for event in events {
            serde_json::from_str::<OsEvent>(event).unwrap_or_else(|error| {
                panic!("could not parse {event}: {error}");
            });
        }
    }
}
