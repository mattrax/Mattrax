//! Android device management runtime.
//!
//! Rust owns enrollment, mTLS, sync, manifest and declaration caching, policy
//! evaluation, setting reconciliation, certificate renewal, SSE wake ups and
//! SQLite persistence. Kotlin implements [`Platform`] and renders [`Snapshot`].

mod crypto;
mod engine;
mod error;
mod http;
mod model;
mod platform;
mod store;

pub use engine::Engine;
pub use error::EngineError;
pub use model::{
    CertificateSnapshot, DeclarationSnapshot, DeclarationStatusSnapshot, DiscoverySnapshot,
    EnrollmentProgress, Intent, OsEvent, ProvisioningExtras, Snapshot,
};
pub use platform::{
    DeviceInfo, DpmCommand, DpmReleaseCommand, DpmResult, DpmScope, FakePlatform, GeneratedKey,
    GoogleAdapterRequest, GoogleAdapterResult, KeyBacking, ManagementRole, NetworkState,
    Notification, PackageInstallRequest, PackageInstallResult, PackageProvider, Platform,
    PlatformError, ProvisioningRequest, ProvisioningResult, ScheduledWork, SigningAlgorithm,
};

#[cfg(test)]
mod tests;
