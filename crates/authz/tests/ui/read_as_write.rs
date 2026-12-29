use mttx_domain::audit::Credential;
use mttx_authz::{Authority, CallerIdentity, Grant, Identity, SecretsRead, SecretsWrite, Tenant};
use mttx_domain::{Actor, Permission, PermissionSet, TenantId};

fn write(_grant: &Grant<SecretsWrite>) {}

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
    let permissions: PermissionSet = [Permission::SecretsRead].into_iter().collect();
    let read = Authority::new()
        .tenant::<SecretsRead, Tenant>(identity, TenantId::from_label("tnt"), &permissions)
        .expect("holds secrets:read");
    write(&read);
}