//! The capabilities Mattrax checks: tenant permissions, the device protocol and
//! the server's system tasks.

use grant::Capability;
use mttx_domain::Permission;
use mttx_domain::audit::SystemTask;

/// A tenant permission as a type, so a requirement can name it. Each permission
/// has exactly one marker.
pub trait PermissionMarker: 'static {
    /// The permission the marker stands for.
    const PERMISSION: Permission;
}

/// Every permission that has a marker. The catalogue is [`Permission::ALL`].
pub const MARKED_PERMISSIONS: &[Permission] = &[
    DeploymentsRead::PERMISSION,
    DeploymentsWrite::PERMISSION,
    DeploymentsApprove::PERMISSION,
    SecretsRead::PERMISSION,
    SecretsWrite::PERMISSION,
    DevicesRead::PERMISSION,
    DevicesManage::PERMISSION,
    DevicesSelfEnroll::PERMISSION,
    ApnsRead::PERMISSION,
    ApnsWrite::PERMISSION,
    TenantsWrite::PERMISSION,
    BillingManage::PERMISSION,
    AuditRead::PERMISSION,
];

/// Lists and gets deployments, exports configuration and downloads files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeploymentsRead;

impl Capability for DeploymentsRead {
    const NAME: &'static str = Permission::DeploymentsRead.name();
}

impl PermissionMarker for DeploymentsRead {
    const PERMISSION: Permission = Permission::DeploymentsRead;
}

/// Creates deployments and uploads their files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeploymentsWrite;

impl Capability for DeploymentsWrite {
    const NAME: &'static str = Permission::DeploymentsWrite.name();
}

impl PermissionMarker for DeploymentsWrite {
    const PERMISSION: Permission = Permission::DeploymentsWrite;
}

/// Approves a deployment, which activates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeploymentsApprove;

impl Capability for DeploymentsApprove {
    const NAME: &'static str = Permission::DeploymentsApprove.name();
}

impl PermissionMarker for DeploymentsApprove {
    const PERMISSION: Permission = Permission::DeploymentsApprove;
}

/// Lists secret names and versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecretsRead;

impl Capability for SecretsRead {
    const NAME: &'static str = Permission::SecretsRead.name();
}

impl PermissionMarker for SecretsRead {
    const PERMISSION: Permission = Permission::SecretsRead;
}

/// Puts and deletes secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecretsWrite;

impl Capability for SecretsWrite {
    const NAME: &'static str = Permission::SecretsWrite.name();
}

impl PermissionMarker for SecretsWrite {
    const PERMISSION: Permission = Permission::SecretsWrite;
}

/// Lists and gets devices and device actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevicesRead;

impl Capability for DevicesRead {
    const NAME: &'static str = Permission::DevicesRead.name();
}

impl PermissionMarker for DevicesRead {
    const PERMISSION: Permission = Permission::DevicesRead;
}

/// Device actions, deleting devices and enrolling shared devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevicesManage;

impl Capability for DevicesManage {
    const NAME: &'static str = Permission::DevicesManage.name();
}

impl PermissionMarker for DevicesManage {
    const PERMISSION: Permission = Permission::DevicesManage;
}

/// Enrolls a device as its user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevicesSelfEnroll;

impl Capability for DevicesSelfEnroll {
    const NAME: &'static str = Permission::DevicesSelfEnroll.name();
}

impl PermissionMarker for DevicesSelfEnroll {
    const PERMISSION: Permission = Permission::DevicesSelfEnroll;
}

/// Reads the APNs certificate state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApnsRead;

impl Capability for ApnsRead {
    const NAME: &'static str = Permission::ApnsRead.name();
}

impl PermissionMarker for ApnsRead {
    const PERMISSION: Permission = Permission::ApnsRead;
}

/// Creates and imports APNs requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApnsWrite;

impl Capability for ApnsWrite {
    const NAME: &'static str = Permission::ApnsWrite.name();
}

impl PermissionMarker for ApnsWrite {
    const PERMISSION: Permission = Permission::ApnsWrite;
}

/// Deletes and restores the tenant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TenantsWrite;

impl Capability for TenantsWrite {
    const NAME: &'static str = Permission::TenantsWrite.name();
}

impl PermissionMarker for TenantsWrite {
    const PERMISSION: Permission = Permission::TenantsWrite;
}

/// Manages the tenant's subscription on Mattrax Cloud Services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BillingManage;

impl Capability for BillingManage {
    const NAME: &'static str = Permission::BillingManage.name();
}

impl PermissionMarker for BillingManage {
    const PERMISSION: Permission = Permission::BillingManage;
}

/// Reads the tenant's audit log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditRead;

impl Capability for AuditRead {
    const NAME: &'static str = Permission::AuditRead.name();
}

impl PermissionMarker for AuditRead {
    const PERMISSION: Permission = Permission::AuditRead;
}

/// Creates a tenant on this server. Not a tenant permission: the creator has no
/// tenant yet. Its grant comes from [`Authority::create_tenant`] once the
/// creation credential has verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TenantsCreate;

impl Capability for TenantsCreate {
    const NAME: &'static str = "tenant:create";
}

/// A managed device speaking the device protocol. Not a tenant permission: a
/// device's grant comes from [`Authority::device`](crate::Authority::device)
/// once the device has authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceProtocol;

impl Capability for DeviceProtocol {
    const NAME: &'static str = "device:protocol";
}

/// A capability a server background task holds. Each one names its task, and
/// the grants it mints record that task as their audit actor.
pub trait SystemCapability: Capability {
    /// The task the capability is for.
    const TASK: SystemTask;
}

/// Deletes expired audit events and deleted tenants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Purge;

impl Capability for Purge {
    const NAME: &'static str = "system:purge";
}

impl SystemCapability for Purge {
    const TASK: SystemTask = SystemTask::Purge;
}

/// Sweeps stale work, such as abandoned drafts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sweep;

impl Capability for Sweep {
    const NAME: &'static str = "system:sweep";
}

impl SystemCapability for Sweep {
    const TASK: SystemTask = SystemTask::Sweep;
}

/// Refreshes device allowances from Cloud Services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllowanceRefresh;

impl Capability for AllowanceRefresh {
    const NAME: &'static str = "system:allowance_refresh";
}

impl SystemCapability for AllowanceRefresh {
    const TASK: SystemTask = SystemTask::AllowanceRefresh;
}
