use mttx_authz::{Authority, Device, DevicesManage, Grant};
use mttx_domain::{DeviceId, DevicePlatform, TenantId};

fn manage(_grant: &Grant<DevicesManage>) {}

fn main() {
    let device = Authority::new().device(
        Device {
            device: DeviceId::from_label("dev"),
            platform: DevicePlatform::Apple,
            origin: None,
        },
        TenantId::from_label("tnt"),
    );
    manage(&device);
}