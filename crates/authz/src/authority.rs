//! The authority: the one place that mints Mattrax grants.

use grant::{Minter, Requirement};
use mttx_domain::{PermissionSet, TenantId};

use crate::{
    DeletedTenant, Denied, Device, DeviceProtocol, Grant, Held, Identity, MattraxAuthority, Server,
    System, SystemCapability, Tenant, TenantsCreate,
};

/// Mints every Mattrax grant. It holds the only [`Minter`] for
/// [`MattraxAuthority`], so a grant is evidence that this type checked it.
///
/// The server creates one instance and keeps it in a private field of its auth
/// module. Nothing else may call [`Authority::new`]: whoever holds an authority
/// can mint any grant, so depot and handler code takes grants as arguments.
///
/// The permission set passed to [`tenant`](Self::tenant) and
/// [`deleted_tenant`](Self::deleted_tenant) must be the one the tenant's access
/// rules evaluated for this identity in this tenant. The authority checks the set
/// it is given and stores it in the grant's identity, so [`upgrade`](Self::upgrade)
/// checks the same set. It does not evaluate access itself.
pub struct Authority {
    minter: Minter<MattraxAuthority>,
}

impl Authority {
    /// Creates the authority. The server calls this once, at start-up. See the
    /// type's docs for who may hold one.
    #[expect(
        clippy::new_without_default,
        reason = "a default authority would let any caller mint grants; construction is explicit"
    )]
    pub fn new() -> Self {
        Self {
            minter: Minter::new(MattraxAuthority(())),
        }
    }

    /// Checks `permissions` against `R` for `identity` in `tenant`, and mints a
    /// grant only if the set holds `R`.
    pub fn tenant<R: Requirement>(
        &self,
        identity: Identity,
        tenant: TenantId,
        permissions: &PermissionSet,
    ) -> Result<Grant<R>, Denied> {
        self.minter.check_and_mint(
            &Held(permissions),
            identity.with_permissions(permissions.clone()),
            Tenant { id: tenant },
        )
    }

    /// Like [`tenant`](Self::tenant), for a soft-deleted tenant.
    pub fn deleted_tenant<R: Requirement>(
        &self,
        identity: Identity,
        tenant: TenantId,
        permissions: &PermissionSet,
    ) -> Result<Grant<R, DeletedTenant>, Denied> {
        self.minter.check_and_mint(
            &Held(permissions),
            identity.with_permissions(permissions.clone()),
            DeletedTenant { id: tenant },
        )
    }

    /// Mints the grant for the creator of a new tenant. Creating a tenant has no
    /// permission to check: the server's creation module verifies the setup secret
    /// or creation grant first, and that verification is the requirement, as device
    /// authentication is for [`device`](Self::device). `creator` is who the verified
    /// credential names, and `tenant` the tenant it may create.
    pub fn create_tenant(
        &self,
        creator: Identity,
        tenant: TenantId,
    ) -> Grant<TenantsCreate, Tenant> {
        self.minter.mint(creator, Tenant { id: tenant })
    }

    /// Mints the grant for a device that has authenticated over the device
    /// protocol. The device's authentication is the requirement, so nothing is
    /// checked here. `tenant` must be the tenant the device authenticated in.
    pub fn device(
        &self,
        device: Device,
        tenant: TenantId,
    ) -> Grant<DeviceProtocol, Tenant, Device> {
        self.minter.mint(device, Tenant { id: tenant })
    }

    /// Mints the grant for a system task acting on one tenant. The capability
    /// names its task, which the grant records as its audit actor.
    pub(crate) fn system<C: SystemCapability>(&self, tenant: TenantId) -> Grant<C, Tenant, System> {
        self.minter
            .mint(System { task: C::TASK }, Tenant { id: tenant })
    }

    /// Mints the grant for a system task that spans every tenant on the server.
    pub(crate) fn system_server<C: SystemCapability>(&self) -> Grant<C, Server, System> {
        self.minter.mint(System { task: C::TASK }, Server)
    }

    /// The authority as background jobs hold it: it mints only system grants.
    pub fn background(&self) -> Background<'_> {
        Background { authority: self }
    }

    /// Re-checks an identity grant against `Q`, for a stronger requirement such as
    /// approving with `force`. It checks the permissions the grant was minted with.
    pub fn upgrade<Q: Requirement, R, S: Clone>(
        &self,
        grant: &Grant<R, S>,
    ) -> Result<Grant<Q, S>, Denied> {
        Q::check(&Held(grant.principal().permissions()))?;
        Ok(self
            .minter
            .mint(grant.principal().clone(), grant.scope().clone()))
    }
}

/// The authority as background jobs hold it. It mints only system grants, for a
/// task acting on the server or on one tenant; it has no way to mint a grant for a
/// person or a device.
#[derive(Clone, Copy)]
pub struct Background<'a> {
    authority: &'a Authority,
}

impl Background<'_> {
    /// Mints the grant for a system task acting on one tenant.
    pub fn system<C: SystemCapability>(&self, tenant: TenantId) -> Grant<C, Tenant, System> {
        self.authority.system::<C>(tenant)
    }

    /// Mints the grant for a system task that spans every tenant on the server.
    pub fn system_server<C: SystemCapability>(&self) -> Grant<C, Server, System> {
        self.authority.system_server::<C>()
    }
}
