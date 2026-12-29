use mttx_authz::{Authority, Device, DeviceProtocol, DevicesManage, Grant};
use mttx_domain::{DeviceId, DevicePlatform, TenantId};

fn manage(_grant: &Grant<DevicesManage>) {}

fn main() {
    let device = Authority::new().attest::<DeviceProtocol>(
        Device {
            device: DeviceId::from_label("dev"),
            platform: DevicePlatform::Apple,
            origin: None,
        },
        TenantId::from_label("tnt"),
    );
    manage(&device);
}