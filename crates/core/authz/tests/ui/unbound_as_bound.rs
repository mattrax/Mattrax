use mttx_domain::audit::Credential;
use mttx_authz::{Authority, CallerIdentity, DevicesManage, Grant, Identity, On, Tenant};
use mttx_domain::{Actor, Permission, PermissionSet, TenantId};

struct Thing;

fn manage(_grant: &Grant<DevicesManage, On<Thing, Tenant>>) {}

fn main() {
    let identity = Identity::new(
        CallerIdentity {
            actor: Actor {
                provider: "oidc:test".to_owned(),
                subject: "ada".to_owned(),
                email: None,
            },
            claims: Default::default(),
        },
        Credential::Cookie,
        None,
        None, None,
    );
    let permissions: PermissionSet = [Permission::DevicesManage].into_iter().collect();
    let grant = Authority::new()
        .tenant::<DevicesManage, Tenant>(identity, TenantId::from_label("tnt"), &permissions)
        .expect("holds devices:manage");
    manage(&grant);
}