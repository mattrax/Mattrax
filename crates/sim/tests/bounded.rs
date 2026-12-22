#![allow(
    clippy::disallowed_methods,
    reason = "the test driver reads its budget and trace files from the environment and disk; the world itself does neither"
)]

//! Random trials of the Mattrax world, bounded so they fit in `cargo test`.
//! Deeper runs belong to the nightly job, with more seeds and steps.

use std::collections::BTreeSet;

use std::path::Path;

use mttx_sim::{Trace, explore, replay_run, shrink};

/// `MTTX_SIM_SEEDS` and `MTTX_SIM_STEPS` deepen a run without editing the test.
fn budget() -> (u64, usize) {
    let read = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    (
        read("MTTX_SIM_SEEDS", 16),
        read("MTTX_SIM_STEPS", 40) as usize,
    )
}

/// The coverage the recorded traces reach. They're part of every run, so a
/// rare label can be pinned by a directed trace instead of luck.
fn recorded_coverage() -> BTreeSet<&'static str> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("regressions");
    let mut covered = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).expect("regressions directory exists") {
        let path = entry.expect("directory entry").path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("trace file reads");
        let trace: Trace = serde_json::from_str(&text).expect("trace file parses");
        covered.extend(replay_run(trace.seed, &trace.actions).coverage);
    }
    covered
}

/// Labels that the trials must reach, or the run proves nothing about them.
const REQUIRED: [&str; 26] = [
    "check-in",
    "replay-refused",
    "enrolled-self",
    "enrolled-shared",
    "enrollment-disabled",
    "enroll-not-granted",
    "complete-before-approval",
    "completion-retried",
    "concurrent-completion",
    "max-devices-reached",
    "cli-sign-in",
    "wrong-code",
    "cli-list",
    "cli-sign-out",
    "idp-unavailable",
    "idp-refused",
    "session-too-old",
    "session-refreshed",
    "refresh-refused",
    "concurrent-approve",
    "cross-site-refused",
    "tenant-id-taken",
    "denied-write",
    "denied-approve",
    "restart",
    "sign-out",
];

#[test]
fn random_trials_hold_every_property() {
    let (seeds, steps) = budget();
    let mut covered = recorded_coverage();
    for seed in 0..seeds {
        let run = explore(seed, steps);
        covered.extend(run.coverage.iter().copied());
        if let Err(failure) = run.result {
            let actions = shrink(seed, &run.actions, failure.property);
            let trace = Trace {
                seed,
                property: Some(failure.property.to_owned()),
                actions,
            };
            panic!(
                "{failure}\nshrunk trace:\n{}",
                serde_json::to_string_pretty(&trace).expect("trace serializes")
            );
        }
    }
    for label in REQUIRED {
        assert!(
            covered.contains(label),
            "no trial reached `{label}`: {covered:?}"
        );
    }
}

#[test]
fn a_seed_always_takes_the_same_trial() {
    let first = explore(3, 12);
    let second = explore(3, 12);
    assert_eq!(first.actions, second.actions);
    assert_eq!(first.result, second.result);
    assert_eq!(first.coverage, second.coverage);
}
