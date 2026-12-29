//! The Apple device as the API reports it: its facts and platform details.

use mttx_api::{DeviceFacts, DevicePlatformDetails};
use mttx_depot::Apple;

use crate::deploy::apple_deploy::policy_facts;

/// Device facts for an Apple device, as the API reports them.
pub(crate) fn device_facts(apple: &Apple) -> DeviceFacts {
    let facts = policy_facts(apple);
    DeviceFacts {
        os: facts.os,
        os_version: facts.os_version,
        model: facts.model,
        serial_number: facts.serial_number,
    }
}

/// Platform details for an Apple device.
pub(crate) fn device_platform_details(apple: &Apple) -> DevicePlatformDetails {
    DevicePlatformDetails::Apple {
        udid: apple.udid.clone(),
        supervised: apple.facts.supervised,
    }
}
