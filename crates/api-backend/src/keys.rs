//! Storage keys for tenant objects.

use mttx_depot::ObjectKind;
use mttx_domain::{Sha256, TenantId};

pub fn config_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/configs/sha256/{}.json", sha.as_hex())
}

pub fn file_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/files/sha256/{}", sha.as_hex())
}

/// Storage key for a compiled Android declaration.
pub fn android_declaration_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!(
        "tenants/{tenant}/android/declarations/{}.json",
        sha.as_hex()
    )
}

/// Storage key for a compiled Android manifest.
pub fn android_manifest_key(tenant: &TenantId, token: &Sha256) -> String {
    format!("tenants/{tenant}/android/manifests/{}.json", token.as_hex())
}

pub fn apple_bundle_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/apple/bundles/{}.json", sha.as_hex())
}

pub fn apple_asset_key(tenant: &TenantId, sha256: &str) -> String {
    format!("tenants/{tenant}/apple/assets/{sha256}")
}

pub fn windows_bundle_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/windows/bundles/{}.json", sha.as_hex())
}

pub fn object_key(tenant: &TenantId, kind: ObjectKind, sha: &Sha256) -> String {
    match kind {
        ObjectKind::File => file_key(tenant, sha),
        ObjectKind::Config => config_key(tenant, sha),
        ObjectKind::AndroidManifest => android_manifest_key(tenant, sha),
        ObjectKind::AndroidDeclaration => android_declaration_key(tenant, sha),
        ObjectKind::AppleBundle => apple_bundle_key(tenant, sha),
        ObjectKind::AppleAsset => apple_asset_key(tenant, sha.as_hex()),
        ObjectKind::WindowsBundle => windows_bundle_key(tenant, sha),
    }
}
