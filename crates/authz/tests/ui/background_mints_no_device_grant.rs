use mttx_authz::{Authority, Grant, SecretsRead};

fn main() {
    let authority = Authority::new();
    let _grant: Grant<SecretsRead> = authority.background().device();
}
