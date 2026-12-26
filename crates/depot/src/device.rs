//! The device record: one row per managed device on either platform.
//!
//! Lifecycle lives in `state`, moved only by the lifecycle machine. Each
//! platform's own fields live in `platform`. Writes go through the depot,
//! which compares `version` and stores the whole record in one transaction.

use android_dm_declarations::DeclarationStatus;
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::DeviceId;
use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

/// Lifecycle state of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, mttx_machine::StoredState)]
pub enum DeviceState {
    Enrolling,
    Enrolled,
    Unenrolling,
    UnenrollUnconfirmed,
    Unenrolled,
    Revoked,
}

impl DeviceState {
    /// Devices in these states count as managed and may be unenrolled.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Enrolling | Self::Enrolled)
    }
}

/// The state an unenroll reverts to. Set exactly while the device is `Unenrolling`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    Enrolling,
    Enrolled,
}

/// The person a device is recorded against: the identity that approved its
/// enrollment. Absent for shared devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrolledUser {
    pub provider: String,
    pub subject: String,
    pub email: Option<String>,
}

/// A managed device on either platform.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub tenant_id: TenantId,
    pub id: DeviceId,
    pub state: DeviceState,
    /// The state an unenroll reverts to. Set exactly while `state` is `Unenrolling`.
    pub unenroll_resume: Option<Resume>,
    /// Advances on every write. A write applies only to the version it read.
    pub version: u64,
    pub manifest_token: Option<Sha256>,
    pub enrolled_user: Option<EnrolledUser>,
    pub enrolled_at: Timestamp,
    pub last_check_in_at: Option<Timestamp>,
    pub platform: Platform,
}

/// The platform-specific part of a device.
#[derive(Clone, Debug, PartialEq)]
pub enum Platform {
    Android(Android),
    Apple(Apple),
}

/// An Android device's own fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Android {
    pub mode: ManagementMode,
    /// The device's P-256 public key, base64 SPKI. Unique per tenant.
    pub public_key_spki: String,
    /// The approval that enrolled the device.
    pub approval_id: String,
    pub request_sequence: u64,
    pub facts: DeviceFacts,
    pub last_status_token: Option<Sha256>,
    pub statuses: Vec<DeclarationStatus>,
    pub last_error: Option<String>,
}

/// An Apple device's own fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Apple {
    /// The device's UDID. Unique per tenant.
    pub udid: String,
    /// The certificate it last authenticated with.
    pub certificate_id: Option<String>,
    pub facts: AppleFacts,
    pub topic: Option<String>,
    pub push_token: Option<Vec<u8>>,
    pub push_magic: Option<String>,
    pub unlock_token: Option<Vec<u8>>,
    pub bootstrap_token: Option<Vec<u8>>,
    pub last_woken_at: Option<Timestamp>,
}

impl Apple {
    /// The push token and magic, once both are known.
    pub fn push(&self) -> Option<(&[u8], &str)> {
        Some((self.push_token.as_deref()?, self.push_magic.as_deref()?))
    }
}

/// What an Apple device reports about itself, stored as the device's facts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppleFacts {
    pub device_name: Option<String>,
    pub model: Option<String>,
    pub model_identifier: Option<String>,
    pub product_name: Option<String>,
    pub os_version: Option<String>,
    pub build_version: Option<String>,
    pub serial_number: Option<String>,
    pub supervised: Option<bool>,
}

/// A data-only change to a device. None of these moves its lifecycle state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceChange {
    AppleFacts(AppleFacts),
    Manifest(Sha256),
    BootstrapToken(Option<Vec<u8>>),
    ClearPush,
    Woken,
}

impl Device {
    pub fn android(&self) -> Option<&Android> {
        match &self.platform {
            Platform::Android(android) => Some(android),
            Platform::Apple(_) => None,
        }
    }

    pub fn android_mut(&mut self) -> Option<&mut Android> {
        match &mut self.platform {
            Platform::Android(android) => Some(android),
            Platform::Apple(_) => None,
        }
    }

    pub fn apple(&self) -> Option<&Apple> {
        match &self.platform {
            Platform::Apple(apple) => Some(apple),
            Platform::Android(_) => None,
        }
    }

    pub fn apple_mut(&mut self) -> Option<&mut Apple> {
        match &mut self.platform {
            Platform::Apple(apple) => Some(apple),
            Platform::Android(_) => None,
        }
    }
}
