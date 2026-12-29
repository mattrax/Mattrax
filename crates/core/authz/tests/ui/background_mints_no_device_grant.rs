use mttx_authz::{Authority, DeviceProtocol, Device, Grant, SecretsRead};
use mttx_domain::TenantId;

fn main() {
    let authority = Authority::new();
    let _grant: Grant<SecretsRead> = authority.background().attest::<DeviceProtocol>(
        Device {
            device: unimplemented!(),
            platform: unimplemented!(),
            origin: None,
        },
        TenantId::from_label("tnt"),
    );
}
