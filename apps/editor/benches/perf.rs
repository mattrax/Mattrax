use std::hint::black_box;
use std::path::{Path, PathBuf};

use criterion::{Criterion, criterion_group, criterion_main};
use mttx_config::{DiskFiles, resolve};
use mttx_definitions::{load, read_dir};
use mttx_policy::{
    Catalog, DocumentKind, Target, check_policy, compile_apple_yaml, compile_windows,
};
use mttx_source::Node;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name)
}

fn definitions_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benches/perf/fixtures/definitions")
}

fn check(
    kind: DocumentKind,
    path: &Path,
    bytes: &[u8],
    target: &Target,
    catalog: &Catalog,
) -> usize {
    let checked = match check_policy(kind, path, bytes, target, catalog, 0, false) {
        Ok(checked) => checked,
        Err(diagnostics) => return diagnostics.len(),
    };
    let node: Node = checked.parsed.document;
    let json = node.to_json(&mut Vec::new());
    let invalid = match kind {
        _ if catalog.is_empty() => None,
        DocumentKind::AppleYaml => compile_apple_yaml(&node, catalog, "perf").err(),
        DocumentKind::WindowsPolicy => compile_windows(&node, catalog, "perf").err(),
        _ => None,
    };
    usize::from(json.is_some()) + invalid.map_or(0, |items| items.len()) + checked.lints.len()
}

fn editor(c: &mut Criterion) {
    let source = load(read_dir(&definitions_dir()).expect("definitions"))
        .source
        .expect("valid definitions");
    let catalog = Catalog::new([source]);
    let target = Target::default();
    let apple_path = fixture("restrictions.apple.yaml");
    let apple = std::fs::read(&apple_path).expect("apple fixture");
    let valid_apple_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../benches/perf/fixtures/tenant/policies/restrictions.apple.yaml");
    let valid_apple = std::fs::read(&valid_apple_path).expect("valid apple fixture");
    let windows_path = fixture("device-lock.windows.yaml");
    let windows = std::fs::read(&windows_path).expect("windows fixture");
    let folder = fixture("folder/mattrax.yaml");

    c.bench_function("editor/definitions_read_and_load_yaml_dir", |b| {
        b.iter(|| black_box(load(read_dir(&definitions_dir()).expect("definitions"))));
    });
    c.bench_function("editor/check_apple_restrictions_typo", |b| {
        b.iter(|| {
            black_box(check(
                DocumentKind::AppleYaml,
                &apple_path,
                &apple,
                &target,
                &catalog,
            ))
        });
    });
    c.bench_function("editor/check_apple_restrictions_valid", |b| {
        b.iter(|| {
            black_box(check(
                DocumentKind::AppleYaml,
                &valid_apple_path,
                &valid_apple,
                &target,
                &catalog,
            ))
        });
    });
    c.bench_function("editor/check_windows_device_lock", |b| {
        b.iter(|| {
            black_box(check(
                DocumentKind::WindowsPolicy,
                &windows_path,
                &windows,
                &target,
                &catalog,
            ))
        });
    });
    c.bench_function("editor/resolve_folder_config", |b| {
        b.iter(|| black_box(resolve(&folder, &DiskFiles)));
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(20).warm_up_time(std::time::Duration::from_secs(1)).measurement_time(std::time::Duration::from_secs(5));
    targets = editor
}
criterion_main!(benches);
