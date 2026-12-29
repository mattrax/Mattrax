//! Apple MDM depot records and operations.

use mttx_domain::audit::{CheckinMessage, CommandStatus, DeviceError, FactChange};
use mttx_domain::{
    Actor, ApnsId, CertificateId, CommandId, CommandKind, DeviceActionKind, DeviceId, TenantId,
    Timestamp,
};
use mttx_sql::sql_row;

use crate::actions::AppleStatus;
use crate::device::{AppleFacts, Device, EnrolledUser};

/// Input to an MDM Authenticate message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleAuthenticateInput {
    pub udid: String,
    pub certificate_id: CertificateId,
    /// The tenant's device limit. A device that doesn't count yet (new,
    /// unenrolling or unenrolled) is refused once the tenant has this many
    /// enrolling or enrolled devices. Read under the tenant row lock.
    pub tenant_max_devices: Option<u32>,
    pub device_name: Option<String>,
    pub model: Option<String>,
    pub model_identifier: Option<String>,
    pub product_name: Option<String>,
    pub os_version: Option<String>,
    pub build_version: Option<String>,
    pub serial_number: Option<String>,
    pub now: Timestamp,
}

/// The outcome of an MDM Authenticate message.
#[derive(Clone, Debug, PartialEq)]
pub enum AppleAuthenticateOutcome {
    Authenticated(Box<Device>),
    /// The certificate has already authenticated a different device.
    CertificateBoundToAnotherDevice,
    /// The device is known with a different serial number.
    SerialNumberMismatch,
    /// The device is new and the tenant is full.
    DeviceLimitReached,
}

/// Input to an MDM TokenUpdate message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleTokenUpdateInput {
    pub topic: String,
    pub token: Vec<u8>,
    pub push_magic: String,
    pub unlock_token: Option<Vec<u8>>,
    pub awaiting_configuration: Option<bool>,
    pub now: Timestamp,
}

sql_row! {
    /// A per-user APNs push channel on an Apple device.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct AppleUserChannelRecord {
        pub tenant_id: TenantId,
        pub device_id: DeviceId,
        pub user_id: String,
        pub user_short_name: Option<String>,
        pub user_long_name: Option<String>,
        pub topic: Option<String>,
        pub push_token: Option<Vec<u8>>,
        pub push_magic: Option<String>,
        pub configured: bool,
        pub updated_at: Timestamp,
        pub created_at: Timestamp,
    }
}

/// Details for creating or updating an Apple user channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleUserChannel {
    pub user_id: String,
    pub user_short_name: Option<String>,
    pub user_long_name: Option<String>,
    pub topic: Option<String>,
    pub push_token: Option<Vec<u8>>,
    pub push_magic: Option<String>,
    pub configured: bool,
    pub now: Timestamp,
}

sql_row! {
    /// A tenant's Apple MDM CA generation. The current one has the highest
    /// generation.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct AppleCaRecord {
        pub tenant_id: TenantId,
        pub issuer_id: String,
        pub generation: u32,
        pub cert_pem: String,
        pub key_storage_key: String,
        pub created_at: Timestamp,
        pub not_after: Timestamp,
    }
}

/// Details for adding a CA generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleCa {
    pub tenant_id: TenantId,
    pub issuer_id: String,
    pub generation: u32,
    pub cert_pem: String,
    pub key_storage_key: String,
    pub created_at: Timestamp,
    pub not_after: Timestamp,
}

/// A certificate issued to an Apple device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleIssuedCertificateRecord {
    pub id: CertificateId,
    pub tenant_id: TenantId,
    /// The device the certificate authenticated, set by Authenticate.
    pub device_id: Option<DeviceId>,
    pub serial: String,
    pub issuer_id: String,
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
    pub binding: AppleCertificateBinding,
}

/// The device and person a certificate was issued for. Only a device
/// reporting this UDID and serial number may authenticate with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleCertificateBinding {
    /// The person the enrollment was for, if any.
    pub enrolled_user: Option<EnrolledUser>,
    pub udid: String,
    pub serial_number: String,
}

/// Details for creating an issued Apple certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleIssuedCertificate {
    pub id: CertificateId,
    pub tenant_id: TenantId,
    pub device_id: Option<DeviceId>,
    pub serial: String,
    pub issuer_id: String,
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub binding: AppleCertificateBinding,
}

/// A tenant's APNs push certificate: a signing request started with
/// `mttx apple apns setup`, or a certificate imported with its own key.
///
/// The newest imported record is the certificate the server pushes with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleApnsRecord {
    pub id: ApnsId,
    pub tenant_id: TenantId,
    pub apple_id: String,
    pub encrypted_key: String,
    pub created_by: Actor,
    pub created_at: Timestamp,
    pub state: ApnsState,
}

/// Where an APNs record is in its lifecycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApnsState {
    /// Signed by Mattrax Cloud Services, waiting for its certificate to be imported.
    Signed { csr_der: Vec<u8>, plist: Vec<u8> },
    /// The certificate imported for this key.
    Imported(ApnsCertificate),
}

/// A validated APNs push certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApnsCertificate {
    pub certificate_pem: String,
    pub topic: String,
    pub fingerprint: String,
    pub not_before: Timestamp,
    pub not_after: Timestamp,
    pub imported_by: Actor,
    pub imported_at: Timestamp,
}

/// Details for creating a signed APNs request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleApnsRequest {
    pub id: ApnsId,
    pub apple_id: String,
    pub encrypted_key: String,
    pub csr_der: Vec<u8>,
    pub plist: Vec<u8>,
    pub created_at: Timestamp,
}

/// Where an imported APNs certificate's key comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApnsImportSource {
    /// The certificate completes the signed request `id`, whose key the server holds.
    Pending { id: ApnsId },
    /// The certificate was issued for a key the caller brought, recorded as a new imported record.
    OwnKey {
        id: ApnsId,
        apple_id: String,
        encrypted_key: String,
        created_at: Timestamp,
    },
}

/// What one Apple command report carries: the check-in it arrived in, the facts and the
/// command it answers, and the errors the device reported for that command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleCommandReport {
    pub checkin: CheckinMessage,
    pub facts: Option<AppleFacts>,
    pub command: Option<CommandId>,
    pub status: AppleStatus,
    /// The device's error chain, as stored on the command.
    pub result: Option<String>,
    pub errors: Vec<DeviceError>,
}

/// The facts that differ between two reads of a device, by name.
pub(crate) fn fact_changes(before: &AppleFacts, after: &AppleFacts) -> Vec<FactChange> {
    [
        (
            "device_name",
            before.device_name.clone(),
            after.device_name.clone(),
        ),
        ("model", before.model.clone(), after.model.clone()),
        (
            "model_identifier",
            before.model_identifier.clone(),
            after.model_identifier.clone(),
        ),
        (
            "product_name",
            before.product_name.clone(),
            after.product_name.clone(),
        ),
        (
            "os_version",
            before.os_version.clone(),
            after.os_version.clone(),
        ),
        (
            "build_version",
            before.build_version.clone(),
            after.build_version.clone(),
        ),
        (
            "serial_number",
            before.serial_number.clone(),
            after.serial_number.clone(),
        ),
        (
            "supervised",
            before.supervised.map(|value| value.to_string()),
            after.supervised.map(|value| value.to_string()),
        ),
    ]
    .into_iter()
    .filter(|(_, before, after)| before != after)
    .map(|(name, before, after)| FactChange {
        name: name.to_owned(),
        before,
        after,
    })
    .collect()
}

pub(crate) fn command_status(status: AppleStatus) -> CommandStatus {
    match status {
        AppleStatus::Acknowledged => CommandStatus::Acknowledged,
        AppleStatus::Error => CommandStatus::Error,
        AppleStatus::CommandFormatError => CommandStatus::CommandFormatError,
        AppleStatus::NotNow => CommandStatus::NotNow,
        AppleStatus::Idle => CommandStatus::Idle,
    }
}

/// The request type Apple names a command by, or `None` for an action Apple devices are not sent.
pub fn apple_request_type(kind: CommandKind) -> Option<&'static str> {
    Some(match kind {
        CommandKind::DeviceInformation => "DeviceInformation",
        CommandKind::Action(action) => match action {
            DeviceActionKind::Restart => "RestartDevice",
            DeviceActionKind::Shutdown => "ShutDownDevice",
            DeviceActionKind::Lock => "DeviceLock",
            DeviceActionKind::Wipe => "EraseDevice",
            DeviceActionKind::Unenroll => "RemoveProfile",
            DeviceActionKind::ClearPasscode => "ClearPasscode",
            DeviceActionKind::EnableLostMode => "EnableLostMode",
            DeviceActionKind::DisableLostMode => "DisableLostMode",
            DeviceActionKind::PlayLostModeSound => "PlayLostModeSound",
            DeviceActionKind::Sync => return None,
        },
    })
}
