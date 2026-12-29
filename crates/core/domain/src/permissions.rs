//! The permission catalogue and built-in roles.
//!
//! This is the one list of permissions. The server's routes, `config-schema`
//! (`mttx validate`) and the deployment check all read it.

use std::collections::BTreeSet;

macro_rules! define_permissions {
    ($($variant:ident => $name:literal, $description:literal;)+) => {
        /// One capability a role can grant in a tenant.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Permission {
            $(
                #[doc = $description]
                $variant,
            )+
        }

        impl Permission {
            /// Every permission, in catalogue order.
            pub const ALL: &'static [Permission] = &[$(Permission::$variant),+];

            /// The name written in configuration, such as `deployments:read`.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Permission::$variant => $name,)+
                }
            }

            /// A short explanation for documentation and the OpenAPI document.
            pub const fn description(self) -> &'static str {
                match self {
                    $(Permission::$variant => $description,)+
                }
            }

            /// Looks a permission up by its configuration name.
            pub fn parse(value: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|permission| permission.name() == value)
            }
        }
    };
}

define_permissions! {
    DeploymentsRead => "deployments:read", "List and get deployments, export configuration, download files";
    DeploymentsWrite => "deployments:write", "Create deployments and upload files";
    DeploymentsApprove => "deployments:approve", "Approve a deployment, which activates it; approving an earlier one is a rollback";
    SecretsRead => "secrets:read", "List secret names and versions";
    SecretsWrite => "secrets:write", "Put and delete secrets";
    DevicesRead => "devices:read", "List and get devices and device actions";
    DevicesManage => "devices:manage", "Device actions, deleting devices, enrolling shared devices";
    DevicesSelfEnroll => "devices:self-enroll", "Enroll a device as its user";
    ApnsRead => "apns:read", "Read the APNs certificate state";
    ApnsWrite => "apns:write", "Create and import APNs requests";
    TenantsWrite => "tenants:write", "Delete and restore the tenant";
    BillingManage => "billing:manage", "Manage and cancel the tenant's subscription on Mattrax Cloud Services. The server publishes it and answers Cloud Services' checks; no server route needs it";
    AuditRead => "audit:read", "Read the tenant's audit log";
}

/// A set of permissions.
pub type PermissionSet = BTreeSet<Permission>;

/// The built-in role that holds every permission.
pub const ADMINISTRATOR: &str = "administrator";
/// The built-in role that lets a person enroll their own devices.
pub const SELF_ENROLLMENT: &str = "self-enrollment";

/// The permissions a built-in role grants, or `None` for any other name.
pub fn built_in_role(name: &str) -> Option<&'static [Permission]> {
    match name {
        ADMINISTRATOR => Some(Permission::ALL),
        SELF_ENROLLMENT => Some(&[Permission::DevicesSelfEnroll]),
        _ => None,
    }
}

/// Whether a set counts as an administrator: any permission besides
/// `devices:self-enroll` alone.
pub fn is_administrator(permissions: &PermissionSet) -> bool {
    permissions
        .iter()
        .any(|permission| *permission != Permission::DevicesSelfEnroll)
}

/// Whether a set may enroll devices: `devices:self-enroll` or `devices:manage`.
pub fn may_enroll(permissions: &PermissionSet) -> bool {
    permissions.iter().any(|permission| {
        matches!(
            permission,
            Permission::DevicesSelfEnroll | Permission::DevicesManage
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_round_trip() {
        let names: BTreeSet<_> = Permission::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(names.len(), Permission::ALL.len());
        for permission in Permission::ALL {
            assert_eq!(Permission::parse(permission.name()), Some(*permission));
        }
        assert_eq!(Permission::parse("account:read"), None);
    }

    #[test]
    fn administrator_holds_everything_and_self_enrollment_is_not_an_administrator() {
        let admin: PermissionSet = built_in_role(ADMINISTRATOR)
            .expect("built-in administrator role")
            .iter()
            .copied()
            .collect();
        assert!(is_administrator(&admin));
        let user: PermissionSet = built_in_role(SELF_ENROLLMENT)
            .expect("built-in self-enrollment role")
            .iter()
            .copied()
            .collect();
        assert!(!is_administrator(&user));
        assert_eq!(built_in_role("helpdesk"), None);
    }
}
