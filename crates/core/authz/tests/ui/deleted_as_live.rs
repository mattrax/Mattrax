use mttx_domain::audit::Credential;
use mttx_authz::{Authority, CallerIdentity, DeletedTenant, Grant, Identity, SecretsRead};
use mttx_domain::{Actor, Permission, PermissionSet, TenantId};

fn live(_grant: &Grant<SecretsRead>) {}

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
    let deleted = Authority::new()
        .tenant::<SecretsRead, DeletedTenant>(identity, TenantId::from_label("tnt"), &permissions)
        .expect("holds secrets:read");
    live(&deleted);
}