//! Public JSON snapshot, intent and OS event types shared with the UI.

use android_dm_declarations::{DeclarationState, DeclarationStatus};
use android_dm_policy::ManagementMode;
use android_dm_protocol::DiscoveryDocument;
use mttx_domain::Timestamp;
use serde::{Deserialize, Serialize};

/// The state the Compose UI renders. One variant per agent state, so the UI's
/// `when` is exhaustive and a new state has to be given a screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "one variant per agent state; the snapshot is built once per UI refresh"
)]
pub enum Snapshot {
    Unenrolled {
        common: CommonSnapshot,
    },
    Enrolling {
        common: CommonSnapshot,
        progress: EnrollmentProgress,
    },
    Enrolled {
        common: CommonSnapshot,
        managed: Box<ManagedSnapshot>,
    },
    Unenrolling {
        common: CommonSnapshot,
        managed: Box<ManagedSnapshot>,
    },
    Wiped {
        common: CommonSnapshot,
    },
}

impl Default for Snapshot {
    fn default() -> Self {
        Self::Unenrolled {
            common: CommonSnapshot::default(),
        }
    }
}

/// Fields every state shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommonSnapshot {
    /// Stable machine-readable error code for the most recent failure.
    pub last_error: Option<String>,
    /// Technical context for the most recent failure, shown to IT administrators.
    pub last_error_detail: Option<String>,
}

/// What an enrolled or unenrolling device shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedSnapshot {
    pub server_url: String,
    pub tenant_name: Option<String>,
    pub tenant_id: String,
    pub device_id: String,
    pub mode: ManagementMode,
    pub last_sync_at: Option<Timestamp>,
    pub sync_in_progress: bool,
    pub user_unenroll_allowed: bool,
    /// Declarations the current manifest asks for, with their evaluated state.
    pub desired: Vec<DeclarationSnapshot>,
    /// Declarations with the state last reconciled onto the device.
    pub declarations: Vec<DeclarationStatusSnapshot>,
    pub device_key: DeviceKeySnapshot,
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

/// Device key information for the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceKeySnapshot {
    pub alias: String,
    pub backing: String,
}

/// The tenant discovered during email enrollment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverySnapshot {
    pub tenant_id: String,
    pub tenant_name: String,
    pub domain: Option<String>,
    pub server_url: String,
    pub server_key_id: String,
    pub server_public_key_spki_b64: String,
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
            server_key_id: document.server_key_id.clone(),
            server_public_key_spki_b64: document.server_public_key_spki_b64.clone(),
            supported_modes: document.supported_modes.clone(),
            enrollment_session_url: document.enrollment_session_url.clone(),
        }
    }
}

/// Progress of an in-flight enrollment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentProgress {
    /// `url` for the tenant enrollment URL, `email` for work-email discovery.
    pub flow: String,
    /// `discovering`, `starting`, `awaiting_approval` or `completing`.
    pub step: String,
    pub mode: Option<ManagementMode>,
    /// The code the approver types in the browser. Shown on the device.
    pub user_code: Option<String>,
    /// Where the approval page is.
    pub authorization_url: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub discovery: Option<DiscoverySnapshot>,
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
    /// The tenant's enrollment URL, `https://<server>/enroll/<tenant ID>`.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CommonSnapshot;

    #[test]
    fn snapshot_json_matches_bridge_contract_keys() {
        let snapshot = Snapshot::Enrolled {
            common: CommonSnapshot::default(),
            managed: Box::new(ManagedSnapshot {
                server_url: "https://mdm.example".into(),
                tenant_name: Some("Acme".into()),
                tenant_id: "tnt_example".into(),
                device_id: "dev_example".into(),
                mode: ManagementMode::DeviceOwner,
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
                device_key: DeviceKeySnapshot {
                    alias: "dev-key-1".into(),
                    backing: "strongbox".into(),
                },
            }),
        };
        let value = serde_json::to_value(&snapshot).expect("serializes");
        assert_eq!(value["state"], "enrolled");
        assert_eq!(value["common"]["last_error"], serde_json::Value::Null);
        for key in [
            "server_url",
            "tenant_name",
            "tenant_id",
            "device_id",
            "mode",
            "last_sync_at",
            "sync_in_progress",
            "user_unenroll_allowed",
            "desired",
            "declarations",
            "device_key",
        ] {
            assert!(value["managed"].get(key).is_some(), "missing {key}");
        }
        assert_eq!(value["managed"]["mode"], "device_owner");
        assert!(value["managed"]["declarations"][0].get("error").is_some());
    }

    #[test]
    fn enrolling_snapshot_carries_the_user_code() {
        let snapshot = Snapshot::Enrolling {
            common: CommonSnapshot::default(),
            progress: EnrollmentProgress {
                flow: "url".into(),
                step: "awaiting_approval".into(),
                mode: Some(ManagementMode::DeviceOwner),
                user_code: Some("ABCD-1234".into()),
                authorization_url: Some(format!(
                    "https://mdm.example/approvals/{}",
                    android_dm_protocol::EnrollmentSessionId::from_label("ens_1")
                )),
                expires_at: None,
                discovery: None,
            },
        };
        let value = serde_json::to_value(&snapshot).expect("serializes");
        assert_eq!(value["state"], "enrolling");
        assert_eq!(value["progress"]["user_code"], "ABCD-1234");
    }

    #[test]
    fn parses_documented_intents_and_events() {
        let intents = [
            r#"{"kind":"sync_now"}"#,
            r#"{"kind":"unenroll"}"#,
            r#"{"kind":"enroll_uri","uri":"mattrax://enroll"}"#,
            r#"{"kind":"enroll_provisioning","extras":{"url":"https://x/enroll/tnt_01J00000000000000000000001","key":"abc","mode":"device_owner"}}"#,
            r#"{"kind":"enroll_email","email":"alice@example.com","mode":"work_profile"}"#,
            r#"{"kind":"enroll_callback","uri":"mattrax://enroll/callback?v=2&session=s&state=t&code=c"}"#,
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
        ];
        for event in events {
            serde_json::from_str::<OsEvent>(event).unwrap_or_else(|error| {
                panic!("could not parse {event}: {error}");
            });
        }
    }
}
