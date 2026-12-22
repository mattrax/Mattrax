#![allow(
    clippy::disallowed_methods,
    reason = "the test driver reads its budget and trace files from the environment and disk; the world itself does neither"
)]

//! Random trials of the Mattrax world, bounded so they fit in `cargo test`.
//! Deeper runs belong to the nightly job, with more seeds and steps.

use std::collections::BTreeSet;

use mttx_sim::{Trace, explore, shrink};

/// `MTTX_SIM_SEEDS` and `MTTX_SIM_STEPS` deepen a run without editing the test.
fn budget() -> (u64, usize) {
    let read = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    (read("MTTX_SIM_SEEDS", 16), read("MTTX_SIM_STEPS", 40) as usize)
}

/// Labels that the trials must reach, or the run proves nothing about them.
const REQUIRED: [&str; 7] = [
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
    let mut covered = BTreeSet::new();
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
        assert!(covered.contains(label), "no trial reached `{label}`: {covered:?}");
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
