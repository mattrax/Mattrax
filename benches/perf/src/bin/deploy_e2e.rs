use std::time::Instant;

use mattrax_perf::fixtures::{definitions_bundle, windows_policy_yaml};
use mttx_testkit::{TestServer, minimal_config};
use serde_json::{Value, json};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn file_ref(sha256: &str, size: u64) -> Value {
    json!({ "$file": { "sha256": sha256, "size": size, "name": "definitions.json" } })
}

#[tokio::main]
async fn main() {
    let deployments: usize = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bundle = definitions_bundle();
    let staged = server.stage_file(&tenant, &bundle);
    let yaml = windows_policy_yaml();

    let mut durations = Vec::with_capacity(deployments);
    for index in 0..deployments {
        let mut config =
            serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).expect("config");
        config["definitions"] = json!([{
            "spec": { "github": "mattrax/configurations@1.0.0" },
            "bundle": file_ref(staged.sha256.as_hex(), staged.size),
        }]);
        config["policies"] = json!([{
            "source": format!("policies/lock-{index}.windows.yaml"),
            "windows": { "bytes": base64_encode(yaml.as_bytes()) },
            "validate": true,
        }]);
        let started = Instant::now();
        let created = server.create_deployment(&tenant, &config).await;
        durations.push(started.elapsed());
        std::hint::black_box(created);
    }
    durations.sort();
    let total: f64 = durations.iter().map(|d| d.as_secs_f64()).sum();
    println!(
        "deployments={} median_ms={:.2} min_ms={:.2} max_ms={:.2} mean_ms={:.2} bundle_bytes={}",
        deployments,
        durations[deployments / 2].as_secs_f64() * 1e3,
        durations[0].as_secs_f64() * 1e3,
        durations[deployments - 1].as_secs_f64() * 1e3,
        total / deployments as f64 * 1e3,
        bundle.len()
    );
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
