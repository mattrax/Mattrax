# 13. Testing system

Depends on: 01 (the determinism seams in §8). Each property below lands with the part that owns the behaviour, so this part grows alongside 02–12 rather than after them.

The goal is tests that find bugs we didn't think of. Hard-coded examples only check the cases someone wrote down. So we encode **properties**: rules about the system that must hold after any sequence of actions, by any actors, in any order. A generator then composes actions to break them, shrinks a failure to the shortest sequence, and replays it exactly.

## Layers

| Layer | What it checks | Tool | Runs in |
|---|---|---|---|
| **Unit and example tests** | One function or one scenario; pinned regressions, including replayed choice traces. | `cargo test`, `vp test` | Every PR |
| **Property tests** | A rule over every generated input to one function or type, with no history. | [`tear-pbt`](https://github.com/anomalyco/tear/tree/dev/crates/tear-pbt) (`#[tear_pbt::test]`) under `cargo test`; `@anomaly/tear/pbt` with `vp test` in `apps/landing` | Every PR |
| **System model tests** | System properties after every step of generated action sequences across the server replicas, CLI, browsers, devices, IdPs and Cloud Services, including concurrent steps, network faults and crashes (part 14). | `crates/sim`, served as a [`tear-host`](https://github.com/anomalyco/tear/blob/dev/web/book/src/content/docs/reference/rust-api.mdx) binary. Search runs only under the `tear test` CLI. Recorded traces replay under `cargo test` without `tear-host` (part 14). | Every PR (bounded), nightly (deep) |
| **Services model tests** | The Cloud Services Worker's own state: drafts, links, billing, webhooks and cron, out of order. | `apps/landing/test/services.tear.ts`, a local host over the Worker, with Stripe stood in at the network boundary | Every PR (bounded), nightly |
| **Journeys** | A handful of real-process flows, including the Android device stream (SSE) and the server against the real Worker: the `mattrax` binary, the landing Worker under `wrangler dev`, the `mttx` binary, and the two web UIs in Playwright. They catch wiring, not logic. | `cargo test --test journeys`, Playwright | Nightly, and before release |
| **Mutation testing** | Whether the suites above notice when logic changes. A surviving mutant is a missing property. | `cargo-mutants` (see "Proving the model can fail") | Nightly |

**Why `tear`.** It provides what is expensive to build well:

- generation driven by the current state (`choices`);
- concurrent steps (`round`);
- shrinking of both inputs and action sequences;
- replay tokens (`tpbt1_` for model tests, `tpbt2_` for property tests);
- coverage requirements;
- a recording viewer (`tear view`).

**What we build ourselves is the Mattrax world** in `crates/sim`: the actors, the actions, the invariants and a deterministic executor, on top of the generic `machine::sim` simulator (part 14). Neither has `tear` types except in one adapter module (`sim/src/tear.rs`) and the host binary. So the same world also replays choice traces under `cargo test` (see "Regressions"), and the engine could be swapped later.

**What we don't use** from `tear`: its process-level determinism (Rings 0–2) and JS system adapters. The Mattrax world runs in one Rust process and is deterministic by construction (part 01 §8).

**Dependencies.** `tear-host` and `tear-pbt` come in as git dependencies pinned to a commit. CI installs `tear-cli` at the same commit (`cargo install --locked --git … --rev …`) on every PR, and Bun for the TypeScript model test.

## `crates/sim`: the Mattrax world

One in-process world per trial, built from the trial's seed (`HostCtx.seed`).

| Part | How it's built |
|---|---|
| **Executor** | One current-thread tokio runtime with `start_paused(true)`, created per trial and owned by the host. Every actor's work runs on it. Nothing in the world starts threads: no SQLite worker threads, no `spawn_blocking`, no runtimes of its own. With nothing off-thread, "no task ready" really means idle, so tokio's automatic time-skipping is safe. |
| **Server replicas** | Two to three `ApiState`s on one depot. Each replica has its own caches, so cache staleness is part of what's tested. Requests go through the real axum router with `tower::ServiceExt::oneshot`, with no sockets. A replica can be restarted with different env, for example a changed server provider, `MATTRAX_SERVICES_URL=off`, or cloud mode. |
| **Depot** | SQLite in memory through `mttx_sql`'s **same-thread mode**: connections run `rusqlite` inline on the calling task, behind the same `SqlitePool` API, instead of on a worker thread each (`crates/sql/src/sqlite.rs:1-2,267-306`). It keeps today's in-memory setup: one connection (`depot-sqlite/src/lib.rs:89-104`), with the pool permit as the only lock. Every query and transaction waits for the permit at an `.await` the scheduler sees, so overlapping actions interleave between transactions. There's no shared cache, no busy handler and no separate write lock. The rule this needs, that no task holds a transaction while taking a second connection, is checked by the world: each `act` and `round` runs under a virtual-time deadline (`tokio::time::timeout`). A task waiting on a permit it already holds leaves the paused runtime idle, which jumps straight to the deadline, and the step fails as `no-quiet` instead of hanging. MySQL is covered by the depot property tests, not by the sim. |
| **File storage** | An in-memory, synchronous `Storage`. `storage-fs` uses `spawn_blocking` (`storage-fs/src/lib.rs:172`). |
| **Clock** | One clock: the sim's `Clock` returns a fixed epoch plus the elapsed paused `tokio::time::Instant`. The "advance" action is `tokio::time::advance`, and tokio's own time-skipping moves the same clock, so state time and timers can't drift apart. |
| **Randomness** | Every ID, secret, nonce and key in every crate linked into the world comes from `Entropy` seeded from the trial seed (part 01 §8). Iteration order is fixed too: no std `HashMap` or `HashSet` with `RandomState` in those crates (part 01 §8). |
| **Network** | Client↔server traffic (devices, CLIs, browsers) and post-commit server effects are messages on `machine::sim`'s simulated network (part 14), which the simulator delivers, drops, duplicates, delays or reorders. Calls a handler waits on (IdP, Cloud Services, APNs signing) go through `Egress` (part 01 §8) to the fakes and resolve within the step, with their fate fixed by the delivery offer. Anything addressed to an unknown host fails the trial. |
| **Identity providers** | Fake OIDC and SAML IdPs (from the testkit, part 01 §7), controllable by actions: add or remove a user from a group, change an email, rotate signing keys, revoke refresh tokens, issue a transient NameID, return a malformed or replayed assertion, go down. Each IdP is the **source of truth** for who its users are and what their claims are, which the properties compare against. |
| **Cloud Services** | `sim::services`, a Rust implementation of the part 06 contract: drafts, `complete`, heartbeat, `apns/sign`, `DELETE tenant-links/me`, the organisation claim through Mattrax SSO, organisations and roles, subscription states. See "Services fake vs the real Worker". |
| **CLI** | `mttx-client` with an in-memory credential store and DPoP keys from `Entropy`. CI is a GitHub Actions or AWS token minted by the fake issuer. |
| **Browsers** | A cookie jar, plus whichever `Origin` the actor claims: the server's, or a cross-site attacker's. |
| **Devices** | Android: the engine's `Agent` machine (part 14) driven by the sim's own shell, with `HttpRequest` effects sent to a replica's router, `Platform` calls to a fake device that keeps DPM state, and stream messages from the replica's wake events. Apple: the testkit's protocol-level client `apple.rs` (profile service, SCEP, check-in). The engine's shell, which owns a runtime and a TLS `TcpStream` (`engine.rs:174`, `http.rs:196`), isn't part of the world. |
| **Attacker** | An actor holding everything an outsider can obtain: leaked `approve_url`s, approval IDs and codes it started itself, its own tenant on the same server, its own Mattrax organisation, cross-site requests, replayed responses. |

### Actions

The generator offers only the actions valid in the current state (`choices`). Valid-looking invalid actions (stale IDs, wrong codes, expired approvals) are offered on purpose.

- **People:**
  - sign in at `/login`, a start URL or an approval;
  - approve or deny with the right or wrong code;
  - sign out;
  - let a session expire.
- **Tenants:**
  - create (each server mode);
  - delete, restore, purge;
  - rotate the enrollment token;
  - link, unlink, revoke on the dashboard.
- **Configuration:**
  - deploy a generated configuration;
  - approve with or without `force`;
  - roll back.

  Generated configurations draw providers, roles, permissions and access entries from small pools, so overlaps, near-duplicates and narrowing gaps come up often.
- **CI:** call any tenant route with a token from a configured or unconfigured issuer, with the right or wrong audience or subject.
- **Devices:**
  - enroll Android by token or by email domain;
  - enroll Apple;
  - retry completion;
  - check in;
  - exceed `max_devices`.
- **Cloud Services:**
  - approve a link as the requester or as another user;
  - Checkout succeeds or is abandoned;
  - change a subscription's status;
  - run the daily cron;
  - remove someone from an organisation;
  - deliver webhooks out of order.
- **Environment:**
  - advance the clock (seconds to months);
  - restart a replica, with or without new env;
  - run purge, the heartbeat, the effect sweep (part 14) or the configuration cache eviction now (part 01 §8);
  - IdP and Cloud Services outages.
- **Probes:** read-only requests that check a property on a real request path. Each probe's reply is judged in `reply`:
  - a request as each live credential to each replica;
  - `GET /tenants` for each actor;
  - a read of both sides of each link.

### Concurrency

`TestInfo.concurrency` is 3. A concurrent step's actions go to different replicas at once, such as:

- two completions of the same approval;
- a refresh race;
- approve against approve;
- purge against restore;
- enrollment at `max_devices`.

The host overrides `round` and returns a `StepScheduler` from `Host::scheduler`:

- `round` polls the step's action futures through the sim's own join on the trial runtime.
- Whenever more than one future is ready, it asks `StepScheduler::pick` which to poll next, with each task labelled by its action kind.
- Interleavings happen at real `.await` points (database, egress, timers), follow `tear test --schedule random|pct`, and are recorded in the token. So a race replays exactly.

`parallel_round` (OS threads) isn't used, because thread order wouldn't replay. No `tokio_unstable` or `rng_seed` is needed.

**Quiet and timers.**

- Inside a step, the only thing that moves time is tokio's automatic time-skipping while every task waits on a timer.
- `Host::settle` drains `ApiState::spawn` work on the trial runtime.
- Long-lived tasks (device streams and their keep-alive, `management/device.rs:443-504`) are cancelled by the host at the end of the step that started them.
- After draining, `settle` checks that `Handle::current().metrics().num_alive_tasks() == 0`, and otherwise reports `no-quiet`. So no task or timer outlives a step, and `Host::next_timer_ns` stays `None`.

CI runs the PR suite with `--twice`, in two separate host processes, to prove each run is deterministic, including across processes.

### System properties

Each property has an owning part and lives in `sim/src/properties/`. A failure names the property. The properties are checked in two places:

- **On the request path.** The host's request wrapper judges every response, from any action or probe, against an oracle. The oracle is the tenant's active configuration evaluated against the IdP's current truth for that identity. A wrong result fails the action's reply.
- **In `check`, after every step.** At the end of each `act` or `round`, once `ApiState::spawn` work is drained, the host copies the rows the properties need (tenants, activations, `tenant_grants`, devices, `device_actions`, `apple_commands`, links, approvals) into a snapshot on the app. `check` reads only that snapshot, `sim::services` state and actor state through `w.app`. It does no I/O, as `tear` requires.

| Property | Owner | Checked |
|---|---|---|
| **Effective access.** A caller's permissions in a tenant equal the evaluation of that tenant's active configuration against the caller's current claims (or token), and are never more. A session older than its provider's `max_session_age` is accepted by no tenant. An OIDC session's claims are never more than 5 minutes behind the IdP. | 02, 03 | request path |
| **No cross-kind identity.** A bearer token never produces a caller that matches a sign-in provider, and a session never matches a token provider. | 03 | request path |
| **Tenant list soundness.** `GET /tenants` returns exactly the tenants where full evaluation gives the caller a permission, so the `tenant_grants` index has no false negatives. | 03 | probe |
| **Always administrable.** Every non-deleted tenant keeps an administrator entry on the server provider (`server-admin-required`), and no approval locks out its approver. Whether that entry still matches a live IdP user is the IdP's business, not a server invariant. | 03, 04 | `check` |
| **Activation is atomic.** `active_version`, `tenant_grants` and `tenants.domain` always match the last row of the activation log, even across concurrent approvals and replica restarts. | 04 | `check` |
| **Domains.** A domain is held by at most one tenant, and only after its TXT record was verified. | 04 | `check` |
| **Single use.** Each approval yields at most one session or device. Each SAML assertion and SCEP challenge is accepted at most once. A typed code mismatch never approves. Completion before approval is refused, so no device exists whose approval never reached `approved`. A retired key (`unenrolled`, `revoked`) never gets a 2xx from completion, and re-enrolling needs a new approval and key. | 02, 05 | request path and `check` |
| **Devices.** At most one device per `(tenant, key)`, a tenant's device count never exceeds `tenant.max_devices`, and a device's `user` is the approver or none (shared, chosen only by `devices:manage`). | 05 | `check` |
| **Sign-out is immediate.** After `DELETE /auth/session` or a refresh refused by the IdP, the next request with that credential fails, on every replica. | 02 | probe |
| **CSRF.** No state-changing request carrying a cross-site `Origin` succeeds, and no cross-site action changes which identity a browser is signed in as. | 02 | request path |
| **Links agree.** Where both sides hold a link, it has the same key. Cloud Services is never `active` on a link the server holds as revoked, or has deleted. A Cloud tenant is linked unless purged. "Server `active` ⇒ Cloud Services `active`" isn't checked per step, because a dashboard or cron revoke reaches the server only on its next signed call. It's a liveness property after `Heal` (part 14). | 06, 07 | `check` (both are in-process state) |
| **Only the requester's organisation.** On Mattrax SSO servers, a tenant is never linked to an organisation the requester didn't approve, and genesis never grants an organisation the requester doesn't belong to. | 06 | `check` |
| **Billing.** Each organisation's self-hosted quantity equals its active self-hosted links. Hosted billable devices follow the formula in part 07. `apns/sign` succeeds exactly when `link_billing` allows it. | 07 | `check` and request path |
| **No secret echoes.** No response body, header or captured log contains a generated secret value: session secrets, IdP refresh tokens, client secrets, link keys, `!Secret` values. `Entropy` records every secret it minted, and the request wrapper scans for them. | all | request path |
| **Legal transitions.** Every transition the depot applied, as logged by the sim's depot wrapper, is a row of its machine's `transitions!` table. | 14 | request path (the apply log) |
| **Stored state is a machine state.** Every row in the snapshot parses into its machine's enum. | 14 | `check` |
| **No 5xx without a cause.** A 500 is a failure unless the step injected an outage, and an outage yields a 503 with the documented error code. The one other 503 is `session-refreshing`, for a request whose session another request is refreshing. | all | request path |

### Healing and liveness

Every trial ends with the `Heal` offer from part 14, which is the only offer once the step limit is reached. It stops faults, delivers every message, and jumps from timer to timer, running due `run_once` jobs, up to a 97-hour horizon that covers every reviewed recovery constant, including Cloud Services' daily cron. The "eventually" properties then must hold, or the trial fails as `no-convergence`.

### Coverage

The request wrapper runs inside the host, which can't reach `World`. So each host reply carries the notable events it saw. `Test::reply` calls `w.emit` for them, and `check` collects them from `w.events()` as labels. `TestInfo.cover` declares the requirements, with `min_percent: 0` meaning "at least once per run". Required labels:

- `concurrent-completion`, `refresh-race`, `concurrent-approve`;
- `lockout-refused`, `wrong-code`, `session-too-old`, `domain-taken`;
- `link-refused-cleaned-up`, `webhook-out-of-order`, `max-devices-reached`;
- `response-dropped-after-commit`, `crash-after-commit`, `agent-crash-after-persist`, `duplicate-delivery`, `healed`.

A run that never reaches one of these fails instead of passing quietly.

### Test variants

`tear test` doesn't forward flags to a host, so variants are separate tests served by the same binary, selected with `--test`. There's one. Worlds with real sockets (MySQL, the Worker under `wrangler dev`) can't run on the paused runtime, so MySQL is covered by the depot property tests, and the Worker by its own model test and the journeys:

| Test ID | World | Replayable |
|---|---|---|
| `mattrax` | SQLite, `sim::services` | Yes |

## Property tests (no history)

These live beside the code they test and run under `cargo test` or `vp test`:

| Area | Properties |
|---|---|
| Access matching (03) | Adding an entry never removes permissions. Narrowing an entry never adds permissions. Permissions are the union over entries, regardless of entry order. The compile-time narrowing rule matches validation for every server provider kind. |
| Index (03) | For any configuration and any caller, the index lookup's candidates ⊇ the tenants full evaluation accepts. Email and claim canonicalisation is idempotent. |
| Identity keys (02) | Distinct providers give distinct keys. Sign-in and token keys never collide. An inline SAML identity is independent of certificate order. |
| Configuration (03, 04) | Every configuration `validate` accepts survives export to YAML and re-import unchanged. Genesis always validates and satisfies `server-admin-required`. Validation is the same offline and on the server for `Unknown` server providers. |
| Protocol edges (02) | DPoP `htu` normalisation is idempotent and equal for equivalent URLs. Proofs older than 60 seconds or with a wrong `ath` are always refused. The `SafeResolver` URL check refuses every private, loopback and link-local address in every IPv4, IPv6 and IPv4-mapped spelling. |
| SAML and OIDC mapping (02) | Claim extraction is total. Transient NameIDs are always refused. `email` is set only when verified. |
| Origins (07) | `isServerOrigin` accepts exactly bare `https` origins plus loopback `http`. Platform origins are never accepted for self-hosted links. |
| Billing (07) | `link_billing` matches its table for every link and organisation state. Metering never bills the free allowance twice. Quantity sync is idempotent. |
| Depot (01, 04, 05) | Conformance as properties on SQLite and MySQL: `ephemeral_insert`, `take` and `update` linearise under concurrent callers; lease acquisition gives at most one holder; activation is all or nothing. |

## Services fake vs the real Worker

`sim::services` is fast and deterministic, but it's a second implementation of the contract. Two things keep it honest:

1. **The Services model test drives the real Worker logic.** `apps/landing/test/services.tear.ts` runs the Worker's Effect app as a local host, with an in-memory D1 and Stripe stood in at the network boundary. Its invariants are the Cloud Services rows of the table above: drafts, idempotent `complete`, `setLinkStatus` quantities, revoke rules, metering, webhooks out of order.

   For this to replay, the Worker reads time, randomness and Stripe through Effect services (`Clock`, `Random`, and an `HttpClient` layer for Stripe and SES). `links.ts`, `accounts.ts` and the Stripe calls stop calling `Date.now`, `crypto.getRandomValues` and `fetch` directly. Part 07 owns these seams.
2. **The journeys run the real `mattrax` binary against the real Worker** under `wrangler dev`, nightly, so a contract difference fails a journey.

## Regressions

- **Tokens are for debugging.** A `tpbt1_` token replays a choice tape, so any change to `choices()`, weights or generators invalidates old tokens. Use it to reproduce, shrink and `tear view` a failure while fixing it.
- **The permanent regression is the choice trace** (part 14). It's every choice in the shrunk run, recorded by label (for example "deliver `HttpRequest` #4 to replica 2" or "crash agent after persist") and saved as JSON in `sim/regressions/<name>.json`. `cargo test` replays every trace through `machine::sim` without `tear`. Labels, not indices, keep a trace valid when the model offers new choices. When the fix is local, a short unit test for the shrunk case is added too.
- **Property tests** (`tpbt2_`) keep their failures in `.tear-failures/`, which `cargo test` replays. The minimal input also becomes a pinned example.

## Proving the model can fail

A property nobody has seen fail proves nothing. Two mechanisms, without planting bugs in production code:

- **Mutation testing.** `cargo-mutants` runs nightly over:
  - `api-backend/src/access.rs`;
  - session acceptance and refresh;
  - approvals;
  - activation;
  - the link callback;
  - the depot's `ephemeral_*` and activation SQL.

  Its test command is `cargo test`. That includes the choice traces, the property tests, and `sim/tests/bounded.rs`. When `tear` is on `PATH` (it always is in the nightly job), `bounded.rs` runs `tear test --host <bin> --test mattrax --runs 100`, where `<bin>` is the already-built host binary (`env!("CARGO_BIN_EXE_mattrax-sim")`, inside the mutated scratch copy), so `tear` doesn't rebuild. The mutants job sets an explicit per-mutant timeout. A mutant that survives becomes an issue: either a missing property or dead code.
- **Fakes that misbehave on purpose.** The fakes have adversarial modes the generator turns on: an IdP replays an old assertion, Cloud Services returns an existing link for a new draft, a webhook arrives twice. These test that the server copes, not that the fakes work.

## Running

| Command | When |
|---|---|
| `cargo test` | Units, examples, properties and choice traces. Every PR. |
| `tear test crates/sim --test mattrax --runs 200 --twice` | Every PR, with a time budget. |
| `tear test crates/sim --test mattrax --runs 5000 --concurrency 3` | Nightly. |
| `vp test` (in `apps/landing`) and `tear test apps/landing/test/services.tear.ts --runs 200` | Every PR. |
| `cargo mutants` (the modules above) | Nightly. |
| Journeys and Playwright | Nightly and before release. |

Failures print the replay command (`tear test crates/sim --test mattrax --replay tpbt1_…`) and can be recorded and stepped through with `tear view`.

## What changes in existing tests

- The integration tests in `crates/api-backend/tests` stay as example tests. Each part rewrites its own (parts 02–07).
- Where a file asserts a rule over many hand-picked cases (`access.rs`, `api_access.rs`, `oauth_security.rs`), the rule moves into a property, and the examples that remain are pinned regressions.
- `crates/testkit` provides the building blocks `crates/sim` uses: fake IdPs, the fake issuer, DPoP helpers, the device clients and `TestServerBuilder`, all taking `Clock` and `Entropy`. `sim` adds replicas, actors, actions, the executor and properties on top.
- No test checks an external library's behaviour, and no test restates its implementation (AGENTS.md).