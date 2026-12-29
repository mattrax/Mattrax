#![allow(
    clippy::disallowed_methods,
    reason = "the test driver reads its budget and trace files from the environment and disk; the world itself does neither"
)]

//! Recorded traces replay under `cargo test` without any search tool. Each file
//! in `regressions/` is a trial that once failed, or one that pins behaviour
//! worth keeping, and must pass against the current code. A file is either a
//! labelled choice trace (`steps`, from a tear failure's `choice trace:`),
//! replayed through `machine::sim` and healed, or a seed and its actions.

use mttx_sim::Trace;

/// Writes a trial's trace to `MTTX_SIM_RECORD`. Run it deliberately:
/// `MTTX_SIM_RECORD=crates/testing/sim/regressions/name.json cargo test -p mttx-sim --test regressions -- --ignored record`.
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
