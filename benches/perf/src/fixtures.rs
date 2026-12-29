use std::path::Path;

use mttx_definitions::{bundle, load, read_dir};

pub fn definitions_bundle() -> Vec<u8> {
    let files = read_dir(&crate::definitions_dir()).expect("definitions fixture");
    let source = load(files).source.expect("definitions fixture is valid");
    bundle(&source)
}

pub fn windows_policy_yaml() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/tenant/policies/device-lock.windows.yaml"),
    )
    .expect("windows fixture")
}
