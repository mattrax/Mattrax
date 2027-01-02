#![allow(
    clippy::disallowed_methods,
    reason = "the test driver reads its budget and trace files from the environment and disk; the world itself does neither"
)]

//! Random trials of the Mattrax world, bounded so they fit in `cargo test`.
//! Deeper runs belong to the nightly job, with more seeds and steps.

use std::collections::BTreeSet;

use std::path::PathBuf;

use mttx_machine::sim::Step as SimStep;
use mttx_sim::{
    Recorded, Trace, explore, explore_choices, property_of, replay_choices, shrink, shrink_choices,
};

/// `MTTX_SIM_SEEDS` and `MTTX_SIM_STEPS` deepen a run without editing the test.
fn budget() -> (u64, usize) {
    let read = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    (
        read("MTTX_SIM_SEEDS", 24),
        read("MTTX_SIM_STEPS", 40) as usize,
    )
}

fn parallel_map<T, U>(items: &[T], map: impl Fn(&T) -> U + Sync + Send) -> Vec<U>
where
    T: Sync,
    U: Send,
{
    if items.is_empty() {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism()
        .map_or(1, |value| value.get())
        .min(items.len());
    std::thread::scope(|scope| {
        let map = &map;
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    (worker..items.len())
                        .step_by(workers)
                        .map(|index| (index, map(&items[index])))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut indexed = handles
            .into_iter()
            .flat_map(|handle| match handle.join() {
                Ok(indexed) => indexed,
                Err(payload) => std::panic::resume_unwind(payload),
            })
            .collect::<Vec<_>>();
        indexed.sort_by_key(|(index, _)| *index);
        indexed.into_iter().map(|(_, value)| value).collect()
    })
}

/// The coverage the recorded traces reach. They're part of every run, so a
/// rare label can be pinned by a directed trace instead of luck.
fn recorded_traces() -> (BTreeSet<&'static str>, Vec<String>) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("regressions");
    let paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("regressions directory exists")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    assert!(!paths.is_empty(), "no traces in {}", dir.display());
    let runs = parallel_map(&paths, |path| {
        let text = std::fs::read_to_string(path).expect("trace file reads");
        let trace: Recorded = serde_json::from_str(&text).expect("trace file parses");
        trace.replay()
    });
    let mut covered = BTreeSet::new();
    let mut failures = Vec::new();
    for (path, run) in paths.iter().zip(runs) {
        if let Err(failure) = run.result {
            failures.push(format!("{} no longer replays: {failure}", path.display()));
        }
        covered.extend(run.coverage);
    }
    (covered, failures)
}

/// Random trials, as actions and as choices through the machine simulator,
/// hold every property; together with the recorded traces they reach every
/// required label. `MTTX_SIM_CHOICE_SEEDS` deepens the choice trials.
#[test]
fn random_trials_hold_every_property() {
    let (seeds, steps) = budget();
    let (mut covered, mut failures) = recorded_traces();
    let (choice_coverage, choice_failures) = choice_trials();
    covered.extend(choice_coverage);
    failures.extend(choice_failures);
    let seeds = (0..seeds).collect::<Vec<_>>();
    let runs = parallel_map(&seeds, |seed| {
        let run = explore(*seed, steps);
        let failure = run.result.err().map(|failure| {
            let actions = shrink(*seed, &run.actions, failure.property);
            let trace = Trace {
                seed: *seed,
                property: Some(failure.property.to_owned()),
                actions,
            };
            format!(
                "{failure}\nshrunk trace:\n{}",
                serde_json::to_string_pretty(&trace).expect("trace serializes")
            )
        });
        (run.coverage, failure)
    });
    for (coverage, failure) in runs {
        covered.extend(coverage);
        if let Some(failure) = failure {
            failures.push(failure);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    for label in mttx_sim::REQUIRED
        .iter()
        .copied()
        .chain(mttx_sim::module_required())
    {
        assert!(
            covered.contains(label),
            "no trial reached `{label}`: {covered:?}"
        );
    }
}

/// Random runs through the machine simulator: lost, copied, delayed, crashed
/// and concurrent requests, timers and restarts, then healing and the
/// liveness check. Returns the coverage they reached.
fn choice_trials() -> (BTreeSet<&'static str>, Vec<String>) {
    let seeds = std::env::var("MTTX_SIM_CHOICE_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8u64);
    let seeds = (0..seeds).collect::<Vec<_>>();
    let runs = parallel_map(&seeds, |seed| {
        let run = explore_choices(*seed, u64::from(mttx_sim::tear::MAX_STEPS - 1));
        let failure = run.result.err().map(|failure| {
            let property = property_of(&failure);
            let shrunk = shrink_choices(&failure.trace, &property);
            format!(
                "{}\nshrunk choice trace:\n{}",
                failure.reason,
                serde_json::to_string_pretty(&shrunk).expect("trace serializes")
            )
        });
        (run.coverage, failure)
    });
    let mut covered = BTreeSet::new();
    let mut failures = Vec::new();
    for (coverage, failure) in runs {
        covered.extend(coverage);
        if let Some(failure) = failure {
            failures.push(failure);
        }
    }
    (covered, failures)
}

/// Runs the bounded search under tear when its CLI is on PATH, as in CI, then
/// replays its last trial twice to show the host is deterministic.
#[test]
fn tear_trials_hold_every_property() {
    let probe = std::process::Command::new("tear")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match probe {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("tear --version failed: {status}"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => panic!("could not run tear: {error}"),
    }
    let host = std::env::var("MTTX_SIM_HOST")
        .map(|path| {
            std::fs::canonicalize(&path)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or(path)
        })
        .unwrap_or_else(|_| env!("CARGO_BIN_EXE_mattrax-sim").to_owned());
    let tear = |args: &[&str]| {
        std::process::Command::new("tear")
            .args(["test", "--host", &host])
            .args(["--test", "mattrax", "--json"])
            .args(args)
            .stderr(std::process::Stdio::inherit())
            .output()
            .expect("tear runs")
    };
    let runs = match std::env::var("MTTX_SIM_TEAR_RUNS")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
    {
        Some(0) => return,
        Some(runs) => runs,
        None => 100,
    };
    let runs = runs.to_string();
    let batch = tear(&["--runs", &runs]);
    let report = String::from_utf8_lossy(&batch.stdout);
    assert!(
        batch.status.success(),
        "bounded tear trials failed: {}\n{report}",
        batch.status
    );
    let report: serde_json::Value = serde_json::from_str(&report).expect("tear reports JSON");
    let token = report["lastReplayToken"]
        .as_str()
        .expect("the report names its last trial");
    let replay = tear(&["--replay", token, "--twice"]);
    assert!(
        replay.status.success(),
        "replaying {token} twice diverged: {}",
        String::from_utf8_lossy(&replay.stdout)
    );
}

#[test]
fn a_seed_always_takes_the_same_trial() {
    let first = explore(3, 12);
    let second = explore(3, 12);
    assert_eq!(first.actions, second.actions);
    assert_eq!(first.result, second.result);
    assert_eq!(first.coverage, second.coverage);
}

/// What the tear host shows after each of a few steps from one seed: replies,
/// the next timer and the snapshot. tear compares these across replays.
fn tear_host_frames(seed: u64) -> Vec<String> {
    use mttx_sim::tear::{MattraxHost, Step};
    use tear_host::{Host, HostCtx};

    let ctx = HostCtx {
        seed,
        bug: None,
        services: Default::default(),
        data_dir: String::new(),
        shared_dir: None,
        record_dir: None,
    };
    let host = MattraxHost;
    let mut app = host.open(&ctx).expect("the host opens");
    let mut frames = vec![format!(
        "{:?} {:?}",
        host.next_timer_ns(&app),
        host.observe(&app, &ctx)
    )];
    let steps = [
        ("restart replica-1", None),
        ("act", Some(638_612_551)),
        ("act", Some(1_825_886_458)),
    ];
    for (label, draw) in steps {
        let step = Step {
            label: label.to_owned(),
            fate: None,
            draw,
            goal: false,
        };
        let reply = host.act(&mut app, step, &ctx).expect("the step runs");
        frames.push(format!(
            "{reply:?} {:?} {:?}",
            host.next_timer_ns(&app),
            host.observe(&app, &ctx)
        ));
    }
    frames
}

#[test]
fn the_tear_host_replays_a_seed_exactly() {
    assert_eq!(tear_host_frames(11), tear_host_frames(11));
}

#[test]
fn a_seed_always_takes_the_same_choice_trial() {
    let first = explore_choices(5, 23);
    let second = explore_choices(5, 23);
    assert_eq!(first.trace, second.trace);
    assert_eq!(first.coverage, second.coverage);
}

/// A concurrent step's requests interleave at their `.await` points: the
/// scheduler picks among them, the picks are recorded after the step, and the
/// trace replays the same race.
#[test]
fn concurrent_steps_interleave_and_replay() {
    let raced = (0..32).find_map(|seed| {
        let run = explore_choices(seed, u64::from(mttx_sim::tear::MAX_STEPS - 1));
        run.trace
            .steps
            .windows(2)
            .any(|pair| {
                matches!(&pair[0], SimStep::Offer { with, .. } if !with.is_empty())
                    && matches!(pair[1], SimStep::Pick { .. })
            })
            .then_some(run)
    });
    let run = raced.expect("a seed runs a concurrent step whose requests interleave");
    let replayed = replay_choices(&run.trace);
    assert_eq!(replayed.trace, run.trace);
    assert_eq!(replayed.coverage, run.coverage);
    assert!(run.coverage.contains(&"concurrent-round"));
}
