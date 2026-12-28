//! Named requirements: administrator and enrollment, and the held set that
//! answers for a permission set.

use grant::{AnyOf, Denied, Holds, Requirement, require_any};
use mttx_domain::{Permission, PermissionSet};

use crate::{DevicesManage, DevicesSelfEnroll};

/// Any permission in the tenant besides `devices:self-enroll` alone. A set
/// satisfies it exactly when [`mttx_domain::is_administrator`] accepts it.
#[derive(Clone, Copy, Debug)]
pub struct Admin;

impl Requirement for Admin {
    fn check<H: Holds + ?Sized>(held: &H) -> Result<(), Denied> {
        require_any(&admin_names(), held)
    }

    fn describe() -> Vec<&'static str> {
        admin_names()
    }
}

fn admin_names() -> Vec<&'static str> {
    Permission::ALL
        .iter()
        .filter(|permission| **permission != Permission::DevicesSelfEnroll)
        .map(|permission| permission.name())
        .collect()
}

/// Enrolling a device in the tenant: `devices:self-enroll` or `devices:manage`.
/// A set satisfies it exactly when [`mttx_domain::may_enroll`] accepts it.
pub type Enroll = AnyOf<(DevicesSelfEnroll, DevicesManage)>;

/// A permission set, answering [`Holds`] for each permission by its name.
#[derive(Clone, Copy, Debug)]
pub struct Held<'a>(pub &'a PermissionSet);

impl Holds for Held<'_> {
    fn holds(&self, capability: &'static str) -> bool {
        Permission::parse(capability).is_some_and(|permission| self.0.contains(&permission))
    }
}
