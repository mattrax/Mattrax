#![allow(
    clippy::disallowed_methods,
    reason = "the test driver reads its budget and trace files from the environment and disk; the world itself does neither"
)]

//! Recorded traces replay under `cargo test` without any search tool. Each file
//! in `regressions/` is a trial that once failed, or one that pins behaviour
//! worth keeping, and must pass against the current code. A file is either a
//! labelled choice trace (`steps`, from a tear failure's `choice trace:`),
//! replayed through `machine::sim` and healed, or a seed and its actions.

use std::path::Path;

use mttx_sim::{Recorded, Trace};

#[test]
fn every_recorded_trace_replays() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions");
    let mut replayed = 0;
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("regressions directory exists") {
        let path = entry.expect("directory entry").path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("trace file reads");
        let trace: Recorded = serde_json::from_str(&text).expect("trace file parses");
        if let Err(failure) = trace.replay().result {
            failures.push(format!("{} no longer replays: {failure}", path.display()));
        }
        replayed += 1;
    }
    assert!(replayed > 0, "no traces in {}", dir.display());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Writes a trial's trace to `MTTX_SIM_RECORD`. Run it deliberately:
/// `MTTX_SIM_RECORD=crates/sim/regressions/name.json cargo test -p mttx-sim --test regressions -- --ignored record`.
#[test]
#[ignore = "records a trace on demand"]
fn record() {
    let path = std::env::var("MTTX_SIM_RECORD").expect("MTTX_SIM_RECORD names the output file");
    let seed: u64 = std::env::var("MTTX_SIM_SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .unwrap_or(1);
    let steps: usize = std::env::var("MTTX_SIM_STEPS")
        .ok()
        .and_then(|steps| steps.parse().ok())
        .unwrap_or(25);
    let run = mttx_sim::explore(seed, steps);
    let property = run
        .result
        .as_ref()
        .err()
        .map(|failure| failure.property.to_owned());
    let trace = Trace {
        seed,
        property,
        actions: run.actions,
    };
    let text = serde_json::to_string_pretty(&trace).expect("trace serializes");
    std::fs::write(&path, format!("{text}\n")).expect("trace file writes");
}
