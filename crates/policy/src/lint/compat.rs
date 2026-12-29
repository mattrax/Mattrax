//! Compatibility lints: what a definition or setting needs, checked against the devices a policy targets.

use mttx_definitions::{
    Allowance, AndroidMode, AndroidSupport, AppleSupport, Availability, Scope, WindowsEdition,
    WindowsSupport,
};

use super::Linter;
use crate::target::Platform;

#[derive(Clone, Copy)]
enum Entry<'a> {
    Apple(&'a AppleSupport),
    Windows(&'a WindowsSupport),
    Android(&'a AndroidSupport),
}

impl Linter<'_> {
    /// Checks a definition, or a setting with its own availability, against the
    /// target platform. A setting's entry for the platform overrides the
    /// definition's.
    pub(super) fn check_availability(
        &mut self,
        pointer: &str,
        subject: &str,
        definition: &Availability,
        setting: Option<&Availability>,
    ) {
        let Some(platform) = self.target.platform else {
            return;
        };
        let label = platform_name(platform);
        let listed = !definition.is_empty() || setting.is_some_and(|setting| !setting.is_empty());
        let entry = setting
            .and_then(|setting| entry_for(setting, platform))
            .or_else(|| entry_for(definition, platform));
        let Some(entry) = entry else {
            if listed {
                self.push(
                    "lint-platform",
                    pointer.to_owned(),
                    format!("{subject} isn't available on {label}"),
                    None,
                );
            }
            return;
        };
        let supported = match entry {
            Entry::Apple(support) => support.supported,
            Entry::Windows(support) => support.supported,
            Entry::Android(support) => support.supported,
        };
        if !supported {
            self.push(
                "lint-platform",
                pointer.to_owned(),
                format!("{subject} isn't supported on {label}"),
                None,
            );
            return;
        }
        match entry {
            Entry::Apple(support) => self.apple_support(pointer, subject, label, support),
            Entry::Windows(support) => self.windows_support(pointer, subject, label, support),
            Entry::Android(support) => self.android_support(pointer, subject, support),
        }
    }

    fn apple_support(&mut self, pointer: &str, subject: &str, label: &str, support: &AppleSupport) {
        self.version_window(
            pointer,
            subject,
            label,
            support.introduced.as_deref(),
            support.deprecated.as_deref(),
            support.removed.as_deref(),
        );
        if support.supervised && self.target.supervised == Some(false) {
            self.push(
                "lint-supervised",
                pointer.to_owned(),
                format!("{subject} only applies to supervised devices"),
                None,
            );
        }
        if support.automated_enrollment && self.target.automated_enrollment == Some(false) {
            self.push(
                "lint-enrollment",
                pointer.to_owned(),
                format!(
                    "{subject} only applies to devices enrolled through Automated Device Enrollment"
                ),
                None,
            );
        }
        self.allowance(
            pointer,
            subject,
            support.user_enrollment,
            self.target.user_enrollment,
            "user enrollment",
        );
        self.allowance(
            pointer,
            subject,
            support.shared_ipad,
            self.target.shared_ipad,
            "a shared iPad",
        );
        self.scope(pointer, subject, &support.scopes);
    }

    fn windows_support(
        &mut self,
        pointer: &str,
        subject: &str,
        label: &str,
        support: &WindowsSupport,
    ) {
        self.version_window(
            pointer,
            subject,
            label,
            support.introduced.as_deref(),
            support.deprecated.as_deref(),
            support.removed.as_deref(),
        );
        if !support.editions.is_empty()
            && let Some(edition) = self.target.windows_edition
            && !support.editions.contains(&edition)
        {
            self.push(
                "lint-edition",
                pointer.to_owned(),
                format!(
                    "{subject} doesn't work on Windows {}",
                    edition_name(edition)
                ),
                None,
            );
        }
        self.scope(pointer, subject, &support.scopes);
    }

    fn android_support(&mut self, pointer: &str, subject: &str, support: &AndroidSupport) {
        if let Some(api) = self.target.android_api
            && let Some(introduced) = support.introduced
            && api < introduced
        {
            self.push(
                "lint-android-api",
                pointer.to_owned(),
                format!("{subject} needs Android API level {introduced} or later"),
                None,
            );
        }
        if let Some(deprecated) = support.deprecated
            && self.target.android_api.is_none_or(|api| api >= deprecated)
        {
            self.push(
                "lint-deprecated",
                pointer.to_owned(),
                format!("{subject} is deprecated from Android API level {deprecated}"),
                None,
            );
        }
        if let Some(removed) = support.removed
            && self.target.android_api.is_none_or(|api| api >= removed)
        {
            self.push(
                "lint-removed",
                pointer.to_owned(),
                format!("{subject} was removed in Android API level {removed}"),
                None,
            );
        }
        if !support.modes.is_empty()
            && let Some(mode) = self.target.android_mode
            && !support.modes.contains(&mode)
        {
            self.push(
                "lint-android-mode",
                pointer.to_owned(),
                format!("{subject} doesn't apply to a {}", mode_name(mode)),
                None,
            );
        }
        self.scope(pointer, subject, &support.scopes);
    }

    fn version_window(
        &mut self,
        pointer: &str,
        subject: &str,
        label: &str,
        introduced: Option<&str>,
        deprecated: Option<&str>,
        removed: Option<&str>,
    ) {
        let constraint = self.target.os_version.as_ref();
        if let Some(introduced) = introduced
            && let Some(constraint) = constraint
            && constraint.admits_below(introduced)
        {
            self.push(
                "lint-os-version",
                pointer.to_owned(),
                format!(
                    "{subject} needs {label} {introduced} or later; narrow the policy with `os_version: \">= {introduced}\"`"
                ),
                None,
            );
        }
        if let Some(deprecated) = deprecated
            && constraint.is_none_or(|constraint| constraint.admits_at_or_above(deprecated))
        {
            self.push(
                "lint-deprecated",
                pointer.to_owned(),
                format!("{subject} is deprecated on {label} {deprecated} and later"),
                None,
            );
        }
        if let Some(removed) = removed
            && constraint.is_none_or(|constraint| constraint.admits_at_or_above(removed))
        {
            self.push(
                "lint-removed",
                pointer.to_owned(),
                format!("{subject} was removed from {label} {removed}"),
                None,
            );
        }
    }

    fn allowance(
        &mut self,
        pointer: &str,
        subject: &str,
        allowance: Option<Allowance>,
        actual: Option<bool>,
        channel: &str,
    ) {
        match (allowance, actual) {
            (Some(Allowance::Forbidden), Some(true)) => self.push(
                "lint-enrollment",
                pointer.to_owned(),
                format!("{subject} isn't allowed with {channel}"),
                None,
            ),
            (Some(Allowance::Required), Some(false)) => self.push(
                "lint-enrollment",
                pointer.to_owned(),
                format!("{subject} requires {channel}"),
                None,
            ),
            _ => {}
        }
    }

    fn scope(&mut self, pointer: &str, subject: &str, scopes: &[Scope]) {
        if !scopes.is_empty() && !scopes.contains(&self.target.scope) {
            let channel = match self.target.scope {
                Scope::Device => "device",
                Scope::User => "user",
            };
            self.push(
                "lint-scope",
                pointer.to_owned(),
                format!("{subject} can't be sent in the {channel} scope"),
                None,
            );
        }
    }
}

fn entry_for(availability: &Availability, platform: Platform) -> Option<Entry<'_>> {
    match platform {
        Platform::Ios => availability.ios.as_deref().map(Entry::Apple),
        Platform::Ipados => availability.ipados.as_deref().map(Entry::Apple),
        Platform::Macos => availability.macos.as_deref().map(Entry::Apple),
        Platform::Tvos => availability.tvos.as_deref().map(Entry::Apple),
        Platform::Visionos => availability.visionos.as_deref().map(Entry::Apple),
        Platform::Watchos => availability.watchos.as_deref().map(Entry::Apple),
        Platform::Windows => availability.windows.as_deref().map(Entry::Windows),
        Platform::Android => availability.android.as_deref().map(Entry::Android),
    }
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "iOS",
        Platform::Ipados => "iPadOS",
        Platform::Macos => "macOS",
        Platform::Tvos => "tvOS",
        Platform::Visionos => "visionOS",
        Platform::Watchos => "watchOS",
        Platform::Windows => "Windows",
        Platform::Android => "Android",
    }
}

fn edition_name(edition: WindowsEdition) -> &'static str {
    match edition {
        WindowsEdition::Home => "Home",
        WindowsEdition::Pro => "Pro",
        WindowsEdition::ProEducation => "Pro Education",
        WindowsEdition::Enterprise => "Enterprise",
        WindowsEdition::Education => "Education",
        WindowsEdition::IotEnterprise => "IoT Enterprise",
        WindowsEdition::Se => "SE",
        WindowsEdition::Holographic => "Holographic",
        WindowsEdition::Team => "Team",
    }
}

fn mode_name(mode: AndroidMode) -> &'static str {
    match mode {
        AndroidMode::WorkProfile => "work profile",
        AndroidMode::DeviceOwner => "device owner",
    }
}
