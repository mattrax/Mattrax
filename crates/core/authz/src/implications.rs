//! Implications between requirements. Each impl promises that the implied
//! requirement holds whenever the implying one does. The test table lists every
//! impl beside them, so a new impl without a row shows up in review.

use grant::Implies;
#[cfg(test)]
use grant::{Here, Requirement};
#[cfg(test)]
use mttx_domain::PermissionSet;

use crate::{
    Admin, ApnsRead, ApnsWrite, AuditRead, BillingManage, DeploymentsApprove, DeploymentsRead,
    DeploymentsWrite, DevicesManage, DevicesRead, DevicesSelfEnroll, Enroll, SecretsRead,
    SecretsWrite, TenantsWrite,
};

impl Implies<Admin> for DeploymentsRead {}
impl Implies<Admin> for DeploymentsWrite {}
impl Implies<Admin> for DeploymentsApprove {}
impl Implies<Admin> for SecretsRead {}
impl Implies<Admin> for SecretsWrite {}
impl Implies<Admin> for DevicesRead {}
impl Implies<Admin> for DevicesManage {}
impl Implies<Admin> for ApnsRead {}
impl Implies<Admin> for ApnsWrite {}
impl Implies<Admin> for TenantsWrite {}
impl Implies<Admin> for BillingManage {}
impl Implies<Admin> for AuditRead {}
impl Implies<Enroll> for DevicesManage {}
impl Implies<Enroll> for DevicesSelfEnroll {}

#[cfg(test)]
pub(crate) struct Implication {
    pub(crate) name: &'static str,
    pub(crate) holds: fn(&PermissionSet) -> bool,
}

#[cfg(test)]
fn implied<R, Q, I>(permissions: &PermissionSet) -> bool
where
    R: Requirement + Implies<Q, I>,
    Q: Requirement,
{
    let held = crate::Held(permissions);
    R::check(&held).is_err() || Q::check(&held).is_ok()
}

#[cfg(test)]
pub(crate) const IMPLICATIONS: &[Implication] = &[
    Implication {
        name: "deployments:read => administrator",
        holds: implied::<DeploymentsRead, Admin, Here>,
    },
    Implication {
        name: "deployments:write => administrator",
        holds: implied::<DeploymentsWrite, Admin, Here>,
    },
    Implication {
        name: "deployments:approve => administrator",
        holds: implied::<DeploymentsApprove, Admin, Here>,
    },
    Implication {
        name: "secrets:read => administrator",
        holds: implied::<SecretsRead, Admin, Here>,
    },
    Implication {
        name: "secrets:write => administrator",
        holds: implied::<SecretsWrite, Admin, Here>,
    },
    Implication {
        name: "devices:read => administrator",
        holds: implied::<DevicesRead, Admin, Here>,
    },
    Implication {
        name: "devices:manage => administrator",
        holds: implied::<DevicesManage, Admin, Here>,
    },
    Implication {
        name: "apns:read => administrator",
        holds: implied::<ApnsRead, Admin, Here>,
    },
    Implication {
        name: "apns:write => administrator",
        holds: implied::<ApnsWrite, Admin, Here>,
    },
    Implication {
        name: "tenants:write => administrator",
        holds: implied::<TenantsWrite, Admin, Here>,
    },
    Implication {
        name: "billing:manage => administrator",
        holds: implied::<BillingManage, Admin, Here>,
    },
    Implication {
        name: "audit:read => administrator",
        holds: implied::<AuditRead, Admin, Here>,
    },
    Implication {
        name: "devices:manage => enroll",
        holds: implied::<DevicesManage, Enroll, Here>,
    },
    Implication {
        name: "devices:self-enroll => enroll",
        holds: implied::<DevicesSelfEnroll, Enroll, Here>,
    },
];
