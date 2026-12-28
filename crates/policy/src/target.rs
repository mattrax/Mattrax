//! The devices a policy is meant for, which decides compatibility lints.

use apple_dm_policy::VersionConstraint;
use mttx_definitions::{AndroidMode, Scope, WindowsEdition};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Ios,
    Ipados,
    Macos,
    Tvos,
    Visionos,
    Watchos,
    Windows,
    Android,
}

/// What is known about the devices a policy goes to. `None` means unknown, and
/// unknown facts never produce compatibility lints.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub platform: Option<Platform>,
    /// The OS versions the policy can reach, from its `os_version` condition
    /// (Apple) or the editor's target picker.
    pub os_version: Option<VersionConstraint>,
    pub supervised: Option<bool>,
    pub automated_enrollment: Option<bool>,
    pub user_enrollment: Option<bool>,
    pub shared_ipad: Option<bool>,
    pub scope: Scope,
    pub windows_edition: Option<WindowsEdition>,
    pub android_mode: Option<AndroidMode>,
    pub android_api: Option<u32>,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            platform: None,
            os_version: None,
            supervised: None,
            automated_enrollment: None,
            user_enrollment: None,
            shared_ipad: None,
            scope: Scope::Device,
            windows_edition: None,
            android_mode: None,
            android_api: None,
        }
    }
}
