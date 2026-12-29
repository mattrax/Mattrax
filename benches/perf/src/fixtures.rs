use std::path::Path;

use mttx_definitions::{bundle, load, read_dir};

/// The bundle of the definitions fixture. It is built from the YAML once and kept under
/// `target/perf`, so the YAML parse (and its memory) stays out of benchmarks that measure the server.
pub fn definitions_bundle() -> Vec<u8> {
    let cached = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/perf/definitions.json");
    if let Ok(bytes) = std::fs::read(&cached) {
        return bytes;
    }
    let files = read_dir(&crate::definitions_dir()).expect("definitions fixture");
    let source = load(files).source.expect("definitions fixture is valid");
    let bytes = bundle(&source);
    std::fs::create_dir_all(cached.parent().expect("target dir")).expect("perf cache dir");
    std::fs::write(&cached, &bytes).expect("write cached bundle");
    bytes
}

pub fn windows_policy_yaml() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/tenant/policies/device-lock.windows.yaml"),
    )
    .expect("windows fixture")
}
