---
title: "Testing Mattrax"
titleSuffix: "Mattrax Docs"
description: "How Mattrax is tested: property tests, the simulated Mattrax world in crates/testing/sim, recorded choice traces, and how to add a property or replay a failure."
---

# Testing

Hard-coded examples only check the cases someone thought of. Mattrax encodes
**properties** instead: rules that must hold after any sequence of actions, by
any actors, in any order. A generator composes actions to break a rule,
shrinks a failure to the shortest sequence that still fails, and replays it
exactly.

## Layers

| Layer | What it checks | Tool | Runs |
| --- | --- | --- | --- |
| Unit and example tests | One function or one scenario, and pinned regressions, including replayed choice traces. | `cargo nextest run` | Every PR |
| Property tests | A rule over every generated input to one function or type, with no history. | `tear-pbt` (`#[tear_pbt::test]`) under `cargo nextest run`. The landing site uses `fast-check` under `vp test`. | Every PR |
| System model tests | System rules after every step of generated action sequences across replicas, CLIs, browsers, devices, identity providers and Cloud Services, including concurrent steps, network faults and crashes. | `crates/testing/sim`, served by `tear`. Recorded traces replay under `cargo nextest run` without `tear`. | Every PR (bounded), nightly (deep) |
| Journeys | Real-process flows: the `mattrax` binary against Keycloak (OIDC and SAML) and against Mattrax Cloud Services run from the landing dev server, with the web UI and `mttx`, driven by Playwright. They catch wiring, not logic. | `pnpm --filter @mattrax/journeys test` (`tests/journeys`; Keycloak from `tests/journeys/compose.yaml`) | Nightly, and before release |
| Mutation testing | Whether the suites above notice when logic changes. A surviving mutant is a missing property. | `cargo-mutants` | Nightly |

Each layer has its own job. A rule about one function is a property test beside
that function. A rule about the whole system over time is a property in
`crates/testing/sim`. A bug fix leaves behind a regression that `cargo nextest run` runs.

## Property tests

A property test states a rule that holds for every input, such as "adding an
access entry never removes a permission". Write it with `#[tear_pbt::test]` in
the same file as the code it tests, next to the other tests in that module.

Prefer properties to examples. Don't write tests that only restate the
implementation, or that check an external library's behaviour.

## The simulated world: `crates/testing/sim`

`crates/testing/sim` runs the whole system in one process, from one seed:

- **Executor.** One current-thread runtime with paused time. Nothing in the
  world starts threads, so "nothing is ready" really means the system is idle.
- **Server replicas.** Two or three servers share one in-memory depot. Each has
  its own caches, so cache staleness is tested too. Requests go through the real
  router, with no sockets.
- **Actors.** Browsers, CLIs (`mttx-client` with an in-memory credential store),
  Android and Apple devices, attackers, identity providers and a Cloud Services
  fake.
- **Time, randomness and I/O** go through injected seams (`Clock`, `Entropy`,
  `Egress`, `Files`, `ApiState::spawn`). Clippy rejects direct calls to the wall
  clock, `thread::sleep`, unseeded randomness and bare `tokio::spawn` in every
  crate the world links.

The generator offers only actions that are valid in the current state. It also
offers invalid-looking ones on purpose: stale IDs, wrong codes and expired
handoffs.

A concurrent step runs several actions together: `tear`'s `round`, or a
choice-trace step that lists other offers under `with`. Their requests run on
the trial's runtime at once and interleave only at real `.await` points (the
depot, egress, timers). Whenever more than one can make progress, `tear`'s
`StepScheduler` picks which, by the action's kind, and each pick is recorded,
so a race replays exactly. Afterwards the world reads back what the depot holds
and judges each reply against what any order of the race could have given.

After every step the world drains `ApiState::spawn` work and checks that no
task is still alive on the runtime. A task or timer that outlives its step
fails the run as `no-quiet`.

Trials under `tear` are short, and some events need a long chain of the right
actions first. So each trial also picks a goal from its seed, such as locking
an administrator out or two tenants claiming one domain, and a `goal` choice
generates the next action toward it from the current state.

### Where a property is checked

- **On the request path.** Every response is judged as it arrives, against an
  oracle built from the tenant's active configuration and the identity
  provider's current truth. Use this for rules about one response, such as "a
  caller never gets more permissions than the configuration gives them".
- **In `check`, after every step.** Once the step's background work has been
  drained, the host copies the relevant rows into a snapshot, and `check` reads
  only that snapshot. `check` does no I/O. Use this for rules about stored state,
  such as "the active version always matches the last activation".

### Adding a property

1. Write the rule as one sentence, and decide whether it's judged on the request
   path or in `check`.
2. Add it under `crates/testing/sim/src/properties/`, named after the rule. Read only the
   reply or the snapshot. Don't call the world from inside a property.
3. If the rule needs an action the generator doesn't offer yet, add it to the
   choices for the states where it's valid.
4. If the rule is about a notable event that the run must reach, add a coverage
   label. A run that never reaches a required label fails, so the property can't
   pass by never being exercised. The labels every bounded run needs are
   `mttx_sim::REQUIRED`; `tear` requires them of its trials, and
   `cargo nextest run` of its random trials and recorded traces together. A label
   chance rarely reaches can be steered to with a goal, or pinned by a recorded
   trace.
5. Run `cargo nextest run`, then the bounded model run:

   ```sh
   tear test crates/testing/sim --test mattrax --runs 200
   ```

   To check a run is deterministic, replay its token with `--twice`, which
   replays it in two separate processes and fails on any difference.
   `cargo nextest run` also runs the same seed twice in one process.

## When a run fails

A failure prints the property that broke and a replay token. Replay it with:

```sh
tear test crates/testing/sim --test mattrax --replay tpbt1_…
```

Use `tear view` on the same run to step through the recording. Tokens are for
debugging. Any change to the choices, their weights or the generators makes an
old token point at a different run, so keep the token only until the fix lands.

## Choice traces: the permanent regression

When a bug is fixed, its shrunk run is kept as a **choice trace**, not as a
token. A trace is the list of choices in the run, recorded by label, such as
"deliver `HttpRequest` to replica 2" or "crash the agent after persist". Labels
rather than indices keep a trace valid when the model later offers new choices.

1. After fixing the bug, copy the labelled choices from the shrunk run into
   `crates/testing/sim/regressions/<bug-name>.json`. A `tear` failure prints them after
   `choice trace:`, including the offers of each concurrent step and the
   scheduler's picks.
2. `cargo nextest run` replays every trace through `machine::sim`, then heals and
   checks liveness, whether or not the trace recorded the `heal` step. It
   doesn't need `tear`.
3. If the fix is local to one function, add a short unit test for the shrunk
   case as well.

Property-test failures are kept in `.tear-failures/`, which `cargo nextest run` replays.
The minimal input also becomes a pinned example.

## State machines

Flows with more than one stored state, or that wait, are sans-IO machines in
`crates/core/machine`. Each machine's `Event` type is `Arbitrary`, so a property test
runs arbitrary event sequences through its `step` under `cargo nextest run`. The
simulator logs every transition the depot applies and checks it against the
machine's `transitions!` table, so an illegal transition fails the run.
Each machine also has a bounded exhaustive spec (`mttx_machine::check`) that
explores every reachable state over small event, clock and entropy domains,
and checks its table rows, invariants, that every effect's answers are
accepted, and that a terminal state stays reachable.

## Proving the tests can fail

A property nobody has seen fail proves nothing. Two checks keep the suites
honest:

- **Mutation testing.** `cargo-mutants` runs nightly over access matching,
  session acceptance and refresh, handoffs, activation, and
  the depot's ephemeral-value and activation SQL. A mutant that survives points to
  a missing property, or to dead code.
- **Adversarial fakes.** The identity-provider and Cloud Services fakes have
  modes the generator switches on: a replayed assertion, a dropped or refused
  socket, another server key announcing the world's origin, and creation grants
  for accounts the server doesn't allow. These test that the server copes.

## Running the tests

Use `cargo nextest run -p <crate>` and `-E 'test(<name>)'` while iterating;
`cargo test` runs test binaries one at a time and is much slower. Set
`MATTRAX_SKIP_WEB_BUILD=1` on Rust test and check commands unless you are
testing the web UI build, because debug builds of `mattrax` otherwise run
`pnpm build`. CI runs the Rust checks and tests for the workspace packages
affected by the change (the changed crates and their dependents), and every
job has a hard timeout.

| Command | When |
| --- | --- |
| `pnpm check` (`pnpm typecheck && pnpm lint && pnpm test`) | Typecheck, lint and JS tests. Every PR. |
| `pnpm rust:test` (`MATTRAX_SKIP_WEB_BUILD=1 cargo nextest run --workspace --locked`) | Unit, example, property and choice-trace tests. Every PR. |
| `pnpm rust:doc` | Doc tests; nextest does not run them. Every PR. |
| `pnpm rust:clippy` and `pnpm rust:fmt` | Workspace clippy and formatting. Every PR. |
| `cd apps/editor && cargo clippy --locked -- -D warnings` | Editor clippy. Every PR that changes the editor (it is its own Cargo workspace). |
| `cargo nextest run -p mttx-sim` | Bounded simulator trials and recorded choice traces. Every PR, as part of the affected packages. `MTTX_SIM_HOST=target/release/mattrax-sim` uses a prebuilt host (`cargo build --release -p mttx-sim --bin mattrax-sim`); `MTTX_SIM_SEEDS`, `MTTX_SIM_CHOICE_SEEDS` and `MTTX_SIM_TEAR_RUNS` adjust local trial counts. When `tear` is on `PATH`, it also runs tear trials and replays the last one with `--twice` (`MTTX_SIM_TEAR_RUNS=0` skips them). |
| `tear test crates/testing/sim --host target/release/mattrax-sim --test mattrax --runs 5000 --concurrency 3`, and a replay with `--twice` | Nightly (`.github/workflows/sim.yaml`). |
| `pnpm test` (landing, web UI and lint-rule suites) | Every PR. |
| `cargo mutants` (on the modules listed above) | Nightly. |
| Journeys (`pnpm --filter @mattrax/journeys test`) | Nightly and before release. |

MySQL isn't run inside the simulator. Its behaviour is covered by the depot
property tests, which run the same conformance properties against SQLite and
MySQL. They only run when `MATTRAX_TEST_MYSQL_URL` is set, for example:

```sh
docker run --rm -d --name mattrax-test-mysql -p 3306:3306 \
  -e MYSQL_ROOT_PASSWORD=root -e MYSQL_DATABASE=mattrax_test mysql:8
MATTRAX_TEST_MYSQL_URL=mysql://root:root@127.0.0.1:3306/mattrax_test \
  cargo nextest run -p mttx-depot -p mttx-sql
```

The real Cloud Services Worker is covered by its unit tests and the
journeys.
