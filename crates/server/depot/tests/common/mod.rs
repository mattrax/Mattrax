#![allow(
    clippy::disallowed_methods,
    reason = "test code uses the temp directory and removes its database files"
)]

use mttx_domain::DeploymentId;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mttx_depot::NewDeployment;
use mttx_domain::{Clock, Identifier, Sha256, SystemClock, SystemEntropy, TenantId};

pub fn system_clock() -> Arc<dyn Clock> {
    Arc::new(SystemClock)
}

pub fn new_id<T: Identifier>() -> T {
    T::generate(&SystemClock, &SystemEntropy)
}

pub fn temp_database_path() -> PathBuf {
    std::env::temp_dir().join(format!("mttx-depot-{}.db", new_id::<TenantId>().as_str()))
}

pub fn remove_database(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

/// A deployment of `config`, identified by the config's hash.
pub fn deployment_of(config: Sha256) -> NewDeployment {
    NewDeployment::of(DeploymentId::from_label(config.as_hex()), config)
}

/// A genesis configuration for a test tenant, tagged so its hash is unique.
pub fn genesis(tag: &str) -> NewDeployment {
    NewDeployment {
        message: Some("genesis".to_owned()),
        ..deployment_of(Sha256::from_bytes(tag.as_bytes()))
    }
}
