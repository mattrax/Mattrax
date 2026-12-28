//! Apple MDM depot records and operations.

use mttx_domain::{Actor, ApnsId, CertificateId, DeviceId, TenantId, Timestamp};
use mttx_sql::sql_row;

use crate::device::{Device, EnrolledUser};

/// Input to an MDM Authenticate message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleAuthenticateInput {
    pub tenant_id: TenantId,
    /// Used as the device id when this UDID has not been seen before.
    pub new_device_id: DeviceId,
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
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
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
    pub tenant_id: TenantId,
    pub apple_id: String,
    pub encrypted_key: String,
    pub csr_der: Vec<u8>,
    pub plist: Vec<u8>,
    pub created_by: Actor,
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
        created_by: Actor,
        created_at: Timestamp,
    },
}
