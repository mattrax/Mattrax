//! Storage keys for tenant objects.

use mttx_domain::{Sha256, TenantId};

pub fn config_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/configs/sha256/{}.json", sha.as_hex())
}

pub fn file_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/files/sha256/{}", sha.as_hex())
}
