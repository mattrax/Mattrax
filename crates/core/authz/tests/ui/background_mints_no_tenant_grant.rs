use mttx_authz::{Authority, Grant, SecretsRead};
use mttx_domain::TenantId;

fn tenant() -> TenantId {
    unimplemented!()
}

fn main() {
    let authority = Authority::new();
    let _grant: Grant<SecretsRead> = authority.background().tenant::<SecretsRead>(tenant());
}
