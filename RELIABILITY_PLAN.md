# Mattrax Reliability Plan

**Status:** Draft · December 2026
**Scope:** Rust workspace (`crates/*`, `apps/*`) and Android shell (`apps/android`) — the current product surface.
**Goal:** Make "ready for production" a property we can demonstrate, not a vibe. Every claim about correctness should be backed by an executable check, an invariant enforced by the type system or database, or a documented operational drill.

---

## 1. Where we are today

### What already helps

The codebase has good bones for reliability work:

- **Pure, I/O-free cores exist.** `android-dm-policy` (validation, conditions, merge rules), `android-dm-declarations` (compilation, manifest diff, status evaluation), `mttx-config` (resolution/diagnostics), `mttx-domain` and the protocol crates are mostly pure functions over data. These are the cheapest and most valuable places to apply property testing and fuzzing.
- **Backend contracts are trait-based.** `Depot`, `Storage` and the engine's `Platform` are object-safe traits, which makes alternate implementations, conformance suites, and fault injection practical.
- **There is a depot conformance suite.** `crates/depot/src/conformance.rs` runs the same cases against SQLite (always) and MySQL (when configured). This is the right pattern; it is just not used by CI for MySQL yet, and it is example-based rather than model-based.
- **The Android engine already has a `FakePlatform` and real-protocol integration tests** (`crates/android-dm-engine/src/tests.rs`, 1.7k lines) covering enrollment, mTLS sync, renewal and unenroll, plus a server integration test in `crates/api-backend/tests/android_dm.rs`.
- **Security primitives are explicit**: per-tenant issuing CAs, separate normal/renewal mTLS listeners, AEAD secret envelopes with key IDs, hashed one-time tokens, PKCE, signed blob/upload tokens, leases for PKI work.
- **CI runs `cargo fmt`, `clippy`, and `cargo test --workspace` on every PR**, and releases are pinned to a toolchain.

### Where trust breaks down

These are the concrete gaps that make the current system unsafe to call production-ready:

1. **Most server surface is untested at the decision level.** Only Android DM has an integration test. Auth/session/token flows (`handlers_auth.rs`, `auth.rs`), deployments (`handlers_deployments.rs`), files/secrets, tenants and PKI (`pki.rs`, 797 lines) have essentially no tests. Of ~68 `Depot` methods, conformance covers the domain basics but not handler-level races or authz.
2. **Lifecycle state is encoded as independent nullable timestamps/booleans.** `DeviceRecord` has `enrolled_at`, `unenroll_requested_at`, `unenroll_delivered_at`, `unenroll_acknowledged_at`, `unenroll_completed_at`, `unenroll_cancelled_at`, `unenroll_factory_reset`, alongside a separate `state` column. `EnrollmentSessionRecord` similarly has optional `approved_at`/`consumed_at`/`device_id`/`certificate_id`. Illegal combinations are representable, and nothing except scattered handler code prevents them.
3. **No concurrency model for multi-replica servers.** Read-modify-write transitions, one-time token consumption, deployment approval/promotion and PKI worker leases are only as safe as the exact SQL in each method. No tests run two callers against the same SQLite/MySQL database, and background workers can overlap.
4. **No storage conformance suite or fault/crash tests.** `Storage` has 11 methods with subtle atomicity contracts (`put_verified`, multipart, presign, prefix delete). Only Fs is exercised indirectly; S3 has two unit tests for XML parsing. A failed upload or crash mid-multipart is untested.
5. **Ambient time and randomness everywhere.** `Timestamp::now()`, `SystemTime::now()`, `OsRng`, `Instant::now()` and `tokio::time::sleep` are called directly in server and engine code. Expiry boundaries, renewal math, backoff and stale-state bugs cannot be tested reliably, and deterministic simulation is impossible until this is fixed.
6. **No property-based tests or fuzzing.** Parsers that accept hostile input — YAML config resolution, `mattrax://enroll` URIs and provisioning extras, policy conditions, protocol JSON, S3 XML, PEM/CSR/certificate handling, token/envelope verification — have only example inputs.
7. **Engine state transitions are interleaved with side effects.** `Engine::sync_now`/reconcile both mutate persisted state and call the platform/network inline. There is good intent ("commit manifest and declarations atomically before evaluating"), but crash-between-steps, partial platform application, lost acks and reordering are not systematically tested. Tests are scenario tests, not model-based.
8. **No end-to-end system test across admin → deployment → server → many devices.** The deployment compile → manifest → sync → declaration apply → status report loop is the product's core promise, and no test drives it under failure.
9. **Validation logic can drift between client, CLI and server.** Both CLI and server validate configuration/deployments; duplication is how "rejected locally, accepted remotely" bugs happen.
10. **Operational recovery is undesigned.** Backup/restore consistency across depot + storage, key loss (secret encryption and PKI), rolling upgrades against in-flight workers, database migrations, and expired-certificate mass events have no tests or drills.
11. **Error handling is string-heavy in places and lints are advisory.** `unwrap_used` is `warn`, not denied; production code can panic a request task, and retryable-vs-terminal failures are not a type-level distinction.

The rest of this plan is ordered by leverage: first make the system deterministic and observable, then eliminate illegal states and races by construction, then put property/fuzz/DST harnesses on top.

---

## 2. Guiding principles

1. **Make illegal states unrepresentable, then test the remaining legal states exhaustively.**
   Replace flag/timestamp constellations with explicit state enums and transition functions. A state machine with 6 states and 8 events has ~50 transitions; exhaustive tests are trivial and prove more than 100 hand-written scenarios.
2. **Separate decision from effect.** Pure functions decide what should happen given state + input + time; an executor performs side effects. This applies to the Android engine, PKI worker, deployment/device lifecycle, and HTTP handlers. Pure decision cores are directly testable, fuzzable, and simulatable.
3. **Inject every source of nondeterminism.** No direct clock, RNG, sleeper, DNS or network calls outside composition roots. One seeded RNG and one virtual clock drive both property tests and deterministic simulation.
4. **Test contracts once, at the boundary, against every implementation.** Conformance suites + fault-injecting wrappers for `Depot`, `Storage`, `Platform`, and network. Run the same suite against SQLite, MySQL, Fs, S3/MinIO and simulated implementations.
5. **Enforce critical invariants in the database as a backstop.** Unique constraints, partial indexes, foreign keys, `CHECK` constraints, compare-and-swap updates and fencing tokens — because handler logic will eventually be wrong or run concurrently.
6. **Every production bug becomes a permanent regression artifact** — a shrunk fuzz/property seed, a DST replay seed, a conformance case, or an invariant in the checker.
7. **Avoid tautological tests.** Per `AGENTS.md`: test Mattrax's logic and stated invariants, not external libraries or trivially re-implemented behavior. Prefer one strong invariant/property over many shallow assertions.

---

## 3. Workstream A — Determinism foundations (do first)

Everything else depends on this and it is mostly mechanical.

### A1. Clock abstraction

- Add a `Clock` trait (e.g. `now() -> Timestamp`, `sleep(Duration)` / injected `Sleeper`) in `mttx-domain` or a new `mttx-runtime` crate. Provide `SystemClock` for production and `ManualClock` for tests/simulation.
- Thread it through `ApiState`, `Pki`, worker loops, `Engine`, `Depot` callers (depot methods already take `now: Timestamp` in many places — keep that), rate limiter, and client retry/backoff. Delete direct `Timestamp::now()` / `SystemTime::now()` / `Instant::now()` outside composition roots; add a clippy/CI grep guard.
- Replace `tokio::time::sleep` inside long-lived loops with an injectable sleep/tick so simulation can advance virtual time without waiting.
- Make timestamp arithmetic checked (reject overflow, define behavior at extremes) and standardize UTC. Tests must cover expiry boundaries at `now == expiry - 1s/expiry/expiry + 1s`.

### A2. Randomness and identifiers

- Inject a seedable RNG (e.g. `rand_chacha` behind an `RngSource`) into token generation, PKCE, nonces, certificate serials, ULID generation, backoff jitter and engine tokens. Production uses the OS CSPRNG; tests/simulation use a seeded stream.
- Avoid `HashMap` iteration in any code whose output is persisted, hashed, or used for ordering. Audit and standardize on `BTreeMap`/sorted vectors for canonicalization and token derivation (the declarations crate already sorts manifests — make this an explicit tested invariant).

### A3. Injectable network and mailbox

- The engine's HTTP/SSE layer should sit behind a small `Transport`/client trait (or accept an in-process handler) so tests don't need raw TCP servers for simulation. Keep the existing rustls loopback tests as protocol smoke tests.
- Give background workers (PKI, purge, cleanup) a single explicit "run one step at current virtual time" function (some already exist: `worker_once`, `purge_once`). Tests and simulation call these directly instead of spawning infinite loops.

**Definition of done:** server tests can construct an `ApiState` with a manual clock, seeded RNG, SQLite depot, Fs storage and an in-process HTTP client; engine tests can drive any time passage/interleaving without wall-clock sleeps; a CI grep/deny prevents new ambient time/RNG calls in non-composition code.

---

## 4. Workstream B — State machines and eliminating illegal states

### B1. Enrollment session state machine

Extract from the nullable columns on `EnrollmentSessionRecord` into an explicit state:

`Pending → Approved → Completed(device, certificate)`, plus `Expired`, `Rejected/Cancelled` as needed. Model token-flow vs browser/PKCE approval as transitions on the same machine with explicit event payloads (email, approver, device key).

- Write one pure `transition(state, event, now) -> Result<Next, Error>` in `mttx-domain`/`mttx-depot` and use it in SQLite/MySQL implementations. Persist a `state` column (with legacy columns migrated or dropped) and enforce transitions with `UPDATE ... WHERE id = ? AND state = ?`.
- **Concurrency property:** completing an enrollment with the same token/key is idempotent and returns the same identity; two different keys racing the same token yield exactly one success. Test with two concurrent callers on SQLite and MySQL, plus timestamp expiry race (approved at expiry−ε, completed at expiry+ε).
- Exhaustive table tests over all states × events × time relations, plus property: no sequence of operations produces a completed session without a valid approved token/session, and no consumed token can be reused.

### B2. Device lifecycle state machine

`DeviceState` already exists (`Enrolled`, `Unenrolling`, `Unenrolled`, `UnenrollUnconfirmed`, `Revoked`) but coexists with the unenroll timestamps and booleans. Define legal transitions and events (admin queue unenroll, cancel before delivery, device ack, report completion, cleanup timeout, user unenroll, re-enroll, revocation) in one place.

- Replace the correlated timestamp fields with an explicit sub-state or make them derived/validated by transition code; at minimum add invariant checks that every persisted `DeviceRecord` is internally consistent (e.g. `unenroll_completed_at.is_some() ⇒ state == Unenrolled`, no cancelled-after-completed) and enforce status transitions with CAS SQL.
- **Property:** from any reachable state, any event either returns a valid next state or a typed error; no event ever loses `enroll_delivered` idempotency, and a device acking an old unenroll command after cancellation cannot resurrect an old state.
- Cover user unenrollment policy (`user_unenroll_allowed`), factory reset flag, and cleanup cutoffs with a manual clock around exact boundaries.

### B3. Certificate and PKI lifecycle

Model certificate records explicitly: issued/active → pending confirmation → current → retired/revoked, plus server/issuer/root rotation states and revocation rules. `pki.rs` currently does sequencing via leases and timestamps; refactor into pure planning ("given PKI state + now, which certs/keys should exist and which listener config should be active?") plus a transactional applier.

- Test the **acceptance matrix**: normal listener accepts only active, unexpired, non-revoked certs matching an issuance record for that tenant; renewal listener accepts expired/grace certs only for renewal/confirm routes; revoked/retired/unknown/other-tenant certs are always rejected. Enumerate state × certificate kind × listener × time window exhaustively.
- Test **multi-worker convergence**: two workers racing with manual clocks produce exactly one root/issuer/rotation operation (lease/fencing), never split-brain or overwritten private keys. Inject lease expiry and stale-holder resume to verify fencing tokens prevent stale writes.
- Test CSR validation and key-pinning (SPKI pin computation, reject bad signatures, mismatched/duplicate CSRs) with property/fuzz inputs.
- Test issuer rotation: old issuer remains able to validate existing leaves until they expire; new leaves use the new issuer; listeners reload atomically.

### B4. Deployment lifecycle and publication

Deployments are immutable snapshots with create → approve → promote/rollback, plus redeploy. Formalize the state machine and enforce these invariants in the depot:

- Exactly one active deployment per tenant (unique constraint/trigger + transactional promote that demotes the previous active one in the same transaction).
- Approve/promote require account callers and record the actor; concurrent approve/promote races have one deterministic winner and the loser receives a typed conflict.
- Creating a deployment validates secrets/files/account emails server-side independently of the CLI (already partly in `handlers_deployments.rs`; centralize so it cannot drift from `mttx-config` validation).
- Android compilation (policy conflicts, manifest storage, depot record) is all-or-nothing/idempotent: a crash after storing manifest blobs but before recording must be retry-safe and leave no active partial deployment; a retry must not publish two manifests. Inject storage/depot failures at each step.
- Rollback/redeploy tests verify devices converge back to the earlier manifest and declarations are released correctly.

### B5. Android engine decision/effect split

This is the highest-value refactor in the repo. Today `Engine` owns state, persistence (`Store` on SQLite) and side effects in one mutex-guarded object. Restructure into:

- `EngineCore`: pure over persisted `Snapshot`-like state; inputs are intents, OS events, sync responses, point-in-time observations, and a virtual clock. Output is a list of typed `Effect`s (HTTP request, platform command, schedule wake, persisted-state update, UI/notification).
- An executor that persists the decision atomically **before** performing effects, records effect completion, and treats effects as idempotent/retryable (e.g. platform apply is reconciliation toward declarations, so replay is safe). Reconciliation ledger should make repeated applies and process death between apply and record converge.
- Explicit sub-machines inside: enrollment flow, sync gating, initial-sync-before-command ordering, declaration reconcile (pending/applied/failed/released), certificate renewal (60-day / 2/3 rule, retry backoff, pending confirm), SSE/wake/beacon scheduling, unenroll flow.

Tests to add:

- **Exhaustive transition tables** for each sub-machine.
- **Crash-recovery property:** for any decision point, killing the process (simulated by dropping executor and reloading persisted store) and restarting must converge to the same externally observable state as uninterrupted execution; no duplicate irreversible platform operation; no lost pending ack or status report.
- **Idempotency:** duplicate sync responses, duplicate SSE wakes, duplicate command deliveries, lost responses after server applied request, out-of-order manifest tokens and stale `Unchanged` responses never regress state or lose acks.
- **Persistence upgrade tests:** snapshot serialization round-trip and opening a store written by older schema versions preserves identity/certificates and doesn't brick an enrolled device.

### B6. Policy and declarations (pure logic)

Property tests and model checks for the pure crates:

- **Validation/canonicalization:** parse → validate → canonical bytes is deterministic; equivalent grouped/flat payloads canonicalize identically; token is collision-resistant/content-derived; unknown fields rejected; `deny_unknown_fields` preserved across all formats.
- **Merge rules:** behavior matches stated algebra — disabling flags win, max/min, union/intersection, per-identity conflicts, allowlist empty intersection is an error. Where commutative/associative/idempotent is claimed, assert it; where not, assert order-independent canonical result or explicit conflict. Property: merging a set of non-conflicting active declarations is deterministic regardless of order/source path; adding a duplicate declaration is idempotent; conflict detection is symmetric and complete for provably overlapping conditions.
- **Conditions/disjointness:** `predicates_disjoint` must be sound (never report disjoint for a fact assignment satisfying both). Prove by exhaustive enumeration over small version-constraint domains and random differential evaluation.
- **Manifest/diff/evaluation:** manifest token deterministic and independent of input ordering; `diff_manifest` symmetry/identity laws; evaluation is monotone in facts; status reports are canonical, converge, and never claim `Applied`/failed without matching declaration tokens; compiling the same policy set twice yields identical bytes/IDs.

---

## 5. Workstream C — Property-based testing and fuzzing

Add `proptest` to the workspace (dev-dependency) and `cargo-fuzz` targets. Run property tests in normal CI; run fuzzers continuously/nightly with a corpus, and replay any crash automatically as a regression.

### C1. High-value fuzz targets (ordered by risk)

1. **Configuration resolver (`mttx-config`)**: arbitrary YAML/JSON bytes, `extends` graphs (including cycles), tags (`!Secret`, `!File`), path references, policy expansion. Assert: never panics/hangs; returns structured diagnostics; every diagnostic span is valid in its source; filesystem reads stay within the allowed root/canonical paths; missing/unreadable files produce diagnostics, not crashes; determinism. Also add size/depth limits and test them (billion-laughs/alias bombs are a real DoS class in YAML).
2. **Android enrollment URI / provisioning extras / protocol parsers**: `parse_enroll_uri`, `parse_enroll_callback`, provisioning extras from Android intents, all serde wire types (round-trip valid values, reject malformed with no panic), SSE frame parsing, discovery document validation. Fuzz that server URLs are parsed/validated safely (no unexpected schemes/hosts, no credential leakage).
3. **Policy parser/conditions**: arbitrary YAML/JSON and condition expressions; version-constraint parser; setting registry value validation. Assert total functions with typed issues, canonicalization idempotence, no stack overflow on deep input.
4. **Crypto and tokens**: envelope parsing/decryption (arbitrary ciphertexts/tags/kid/nonces must fail cleanly, never panic; tampering detected), HTTP bearer parsing, signed blob/upload token verification (respect expiry, action, key, base64/format handling), HMAC consistency, constant-time comparison helper behavior, PKCE verification. Property: valid token accepted, single-bit mutation rejected, wrong-purpose token rejected.
5. **Storage key validation and FsStorage path safety**: arbitrary keys/prefixes must either pass validation or be rejected; accepted keys must resolve strictly inside the storage root (no `..`, absolute paths, NUL, separators/backslash tricks, overlong keys), and key normalization must be consistent.
6. **S3 XML/HTTP response parsing** and HTTP handler input parsing: arbitrary headers/query/body must not panic, and malformed requests must map to typed client errors (no leaked internals, no 500 for bad input). Use in-process router fuzzing to assert no panics across all routes.
7. **Certificate/CSR/PEM parsing**: arbitrary DER/PEM must fail cleanly; valid CSR identity/SPKI pin extraction stable.

### C2. Model-based property tests for Depot

Build an in-memory **reference depot** implementing the same semantics with a simple spec-style model (maps + transition rules), then:

- Generate random sequences of depot operations with a seeded RNG and compare results and full observable state after every step against reference for SQLite and MySQL. This catches parity drift between the two SQL implementations — a major current risk since they are ~3.7k lines each.
- Add **linearizability/concurrency tests**: random pairs/threes of concurrent operations on shared entities (token consume, enrollment complete, session refresh single-use, deployment approve/promote, invite/tenant delete, file record transitions) must match one of the valid serial outcomes. Run against file-backed SQLite (WAL, multiple connections) and real MySQL service container in CI.
- Apply a generated-oligarchy of time values around expiry boundaries (past/equal/future) rather than only `now()`.
- Whenever a divergence is found, add a shrinking seed and a deterministic regression case.

### C3. Storage conformance suite

Copy the depot conformance pattern to `mttx-storage`:

- One suite run against Fs and S3 (MinIO/LocalStack in CI), covering: put/get/head/delete/list ordering and pagination, prefix deletion, `Expected` size/sha256 validation (mismatch leaves no object), streaming large bodies, presign method/expiry/key validation, multipart create/parts/complete/abort/resume, event that completing an aborted upload fails, concurrent writers to same key, keys at length limits/edge characters.
- **Fault-injection wrapper** around `Storage`: configurable failures before/after write, truncated streams, mid-stream errors, partial multipart parts, timeouts, duplicate retries. Assert no partial object is visible as complete and retry cleans up/overwrites safely. Test `put_verified` atomicity in particular (fs temp+rename; S3 single PUT/multipart completion).
- Content-addressed usage: property that downloading/reading referenced deployment files matches recorded hash; server constructs all keys through one typed key module (see D4).

### C4. API/service contract and authz tests

- Extract handler decision logic from HTTP adapter where practical (see D3), then build an in-process test harness that calls the real router with SQLite+Fs, manual clock and seeded RNG.
- **Authz matrix test**: for every route × principal kind (anonymous, expired token, revoked token, personal token, session token, GitHub/OIDC actor, non-member account, member of another tenant, deleted tenant, admin token) assert allowed/denied and response class. Include cross-tenant isolation property: probing any tenant/resource ID with another tenant's credentials never reveals existence or data (uniform not-found/forbidden semantics, no timing-dependent logic).
- **Contract tests**: compile-time shared types in `mttx-api` are used by client/CLI/server; add golden snapshot tests for OpenAPI/specta-generated schema and request/response fixtures so accidental breaking changes fail. Test the client against the in-process server (including auth refresh, retry/idempotency behavior, upload/download resumption, error mapping) and version-compatibility fixtures for older clients.
- **Validation parity**: ensure CLI `mttx validate` and server deployment validation call the same shared validation core; property test randomly generated configs/documents produce identical acceptance and issue codes across both paths.
- Target **PKI rotation, worker, purge** with `worker_once`/manual clock scenarios plus injected storage/depot failures.

---

## 6. Workstream D — Architectural refactors that remove bug classes

Testing cannot fix design-level gaps. These refactors reduce the number of bugs that can exist.

### D1. Typed state + transactional CAS + DB constraints everywhere

- Replace parallel nullable lifecycle columns with explicit state enums (B1/B2/B3). Migrate both SQLite and MySQL schemas and test migration from previous versions.
- Every state-changing depot method should be a single transaction with narrow CAS preconditions, returning explicit outcomes (applied / already-applied-idempotent / conflict / not-found / expired). Avoid "read, check in Rust, write" unless protected by a transaction + revision/version column.
- Backstop with constraints: unique active deployment per tenant, unique one-time token hashes, unique current certificate per device/issuer, foreign keys with correct deletes, CHECK constraints for enum values/non-negative counters, uniqueness on content hashes where required. Write tests that attempt invalid/duplicate writes directly and assert rejection.
- Add transaction tests for failure midway: a depot operation that errors must roll back everything (no half-created tenant/deployment/enrollment).

### D2. Idempotency and retry semantics as contracts

Decide and document per mutation: idempotent-by-identity (repeat same enrollment token+key, repeat same deployment version), state-machine prefix (queue unenroll twice yields one command), or requires idempotency key. Surface retryability in error types; client retries only retryable errors. Test lost-response scenarios for every mutating client call: server applied, response lost, client retries → same result, no duplicate side effect.

### D3. Thin HTTP adapters over a testable service core

`api-backend` currently puts substantial logic in large handler modules (`handlers_deployments.rs` 703 lines, `management.rs` 1438 lines, `android_admin.rs` 546, `pki.rs` 797) and tests mostly start at HTTP/TLS. Define service/use-case layer functions taking explicit dependencies (depot, storage, clock, rng, crypto) and returning domain results; HTTP handlers only parse/authenticate/authorize/map results to problem responses. Reuse the same core from the management listener and browser admin pages. This makes exhaustive authz/lifecycle tests fast and avoids duplicating logic between browser and admin APIs.

### D4. Typed storage keys and content-addressed invariants

Centralize key construction in one module using newtypes (e.g. `TenantKey`, `FileKey`, `ManifestKey`) rather than string formatting at call sites. Since assets are content-addressed, enforce that object content hash matches key where applicable (verify on upload and optionally on download for critical config/manifest data). Make orphan cleanup explicit (upload sessions, aborted multipart) and tested. Never join untrusted strings into filesystem paths without the validation layer.

### D5. Unify duplicated decisions

- Config validation/resolution diagnostics: one core used by CLI, server upload/deploy, and future API consumers (avoid drift).
- Deployment compilation and manifest selection: one function used at deploy time and by device sync/status tests.
- Client/server protocol: types and validation live once in shared crates; add compatibility fixtures + versioning strategy so older mobile apps/CLIs are never silently broken by wire changes.
- Enrollment permission/authorization rules: centralize, then exhaustively test roles/accounts/approvers.

### D6. Error and panic hygiene

- Introduce a typed error enum at crate boundaries with retryability/status mapping; replace `Result<_, String>` in core logic.
- Deny `unwrap`/`expect`/indexing panics in production paths (allow only tests with explicit lint attributes), or at least make them fail clippy CI for new code. Add `catch_unwind`/panic isolation at request task and background task boundaries so one bug doesn't poison shared state (and avoid holding locks across `await`; audit `RwLock`/mutex usage in management TLS and engine for poison-cascade).
- Add explicit input limits: request/body sizes, config size/depth/extends count, enrollment field lengths, SSE connection count, rate limits. Test that limits reject cleanly (DoS class).

### D7. Security architecture hardening

- Write an authz/threat-model checklist exercised as tests: token lifetimes/scopes/rotation/revocation; refresh-token replay detection; session binding; CSRF/origin checks on browser pages; secret key rotation and envelope `kid` migration; encryption at rest for PKI keys and secrets; no secret/PII in logs/errors; uniform error responses on auth failures (avoid account/resource enumeration); constant-time comparisons; OIDC/GitHub identity validation (issuer/audience/expiry/nonce, clock skew); admin token handling; rate limiting on email/login/enrollment endpoints; audit log (TODO) of actors and state transitions as both a product need and test oracle.
- Add dependency/supply-chain checks (cargo audit/deny, license/SBOM, locked builds; keep pinned toolchain) and a documented key-loss/rotation recovery plan with tests.

---

## 7. Workstream E — Simulations and Deterministic Simulation Testing (DST)

Once A and B are in place, a simulation harness gives broad coverage of rare interleavings that integration tests can never hit.

### E1. Build `mttx-sim` (or test-only simulation crate)

Deterministic world composed of:

- **Virtual clock + scheduler**: single-threaded deterministic executor where tasks/futures are manually polled or scheduled by a seeded scheduler; time advances only through the clock API. Avoid real Tokio time/network/OS randomness. Consider `turmoil`-style network or a custom in-process dispatcher that deterministic-shuffles message delivery. Keep all iteration ordered.
- **Simulated server(s)**: 1..N replicas over a shared transactional depot. Start with SQLite file/WAL or a model transactional store honoring the same conformance semantics; optionally integrate real SQLite/MySQL calls later. Each replica has its own in-memory caches (PKI TLS configs, rate limiter) and runs `worker_once` driven by virtual time. In-process HTTP router without TLS (protocol/TLS behavior remains covered by existing loopback tests).
- **Simulated storage**: in-memory faultable implementation sharing semantics with conformance suite; supports injected failures/delays/partial writes.
- **Simulated devices**: multiple `EngineCore` instances with persisted state; a simulated Android `Platform` that records effects and can fail, crash, reboot, lose power mid-apply, reorder or drop network messages; simulated network with partitions, duplication, delays, retries, DNS failures, cert expiry. Devices crash/reboot by dropping the core and reloading its persisted store.
- **Workload generator**: seeded random administrator and user actions over virtual time — create tenant, upload files/secrets, validate/create/approve/promote/rollback deployments, enroll via token and browser flows, send syncs/wakes/commands, toggle network/facts, unenroll/revoke, re-enroll, delete/restore tenant, trigger worker steps. Runs thousands of short scenarios nightly; records seed + minimized step log on failure; replaying the seed reproduces exactly.

### E2. Invariants checked continuously (safety) and liveness properties

Implement the invariant checker as a separate module operating on observable state/event log, not trusting implementation internals:

- **Convergence/liveness:** under fair network and no crashing devices, eventually every enrolled non-unenrolled device reports every desired declaration `Applied` and its facts/statuses match; after a deployment promote, all online devices converge to the new manifest within bounded simulated time; after unenroll/revoke, device is no longer accepted by management API even with old certs (treat revocation as immediate server-side safety).
- **Safety:** no cross-tenant access/leakage; one-time tokens/sessions consumed at most once; at most one active deployment per tenant; every accepted device cert maps to a currently valid issuance and tenant/device record and is within validity/revocation rules; secret/KDF/envelope invariants hold; storage never exposes partial content; no command executed twice destructively; no state regresses (e.g. applied declaration reverts without server manifest reason); manifest/declaration content always matches hashes and policy compilation; status ack semantics never claim unsent reports; crash-recovery trace equivalence.
- **Authorization:** every simulated actor (account with tenant membership, GitHub OIDC actor, device cert, admin token) can only affect its tenant/device; inject malicious/mismatched certs and expired tokens.
- **Temporal assertions:** compare device-side and server-side timelines for expiry/renewal/backoff/unconfirmed-unenroll cleanup so behavior around boundaries matches the spec.

### E3. Scenario library beyond random generation

Explicit named scenarios for hard cases: cert renew during network outage and server deploy/replica restart; two workers racing PKI rotation with lease expiry/fencing; sync response lost after server recorded ack; device crash between declaration apply and status persistence; manifest changed while device reports old status; deployment rollback concurrent with devices syncing; tenant delete/restore with in-flight devices; MySQL transaction deadlock/retry (once real MySQL harness exists); clock skew between server/device; enrollment token expiry race; duplicate enrollment retry; user-unenroll toggled while unenroll pending; SSE reconnect storm/duplicate wake; large policy/device counts for performance/backpressure.
Run the workload generator against both model depot and real SQLite/MySQL backends to catch semantics drift.

### E4. Lighter-weight tools alongside DST

- **loom** for critical lock-free/sync primitives if any (e.g. TLS config RwLock swap, sync guards, rate limiter) and specific concurrent futures.
- **stateright**-style explicit state-space exploration (or a tiny exhaustive model checker) for small state machines extracted in B1–B4: enumerate all interleavings of a few clients/workers to prove invariants exhaustively for bounded states, complementing random DST.
- **cargo-mutants** periodically on pure crates to quantify whether tests actually detect logic mutations (target: high kill rate in policy/declarations/config/geometry of conditions).
- Fuzzing integrated with corpus regression; mutation/fuzz findings converted to tests.

---

## 8. Workstream F — Beyond testing: operations, performance, and release confidence

### F1. Migration, backup and recovery tests

- Automated migration tests from every released schema/on-disk format to current for SQLite/MySQL/engine store; forward/backward rollout compatibility (expand-contract migrations) with old and new binaries running simultaneously against the same DB.
- Backup/restore drill with consistency across depot + object storage + secret/PKI keys: restore into fresh environment and verify enrolled devices still sync and renew; document and test what happens if storage/depot backups are mismatched or keys lost (fail closed, clear operator diagnostics). Codify restore as a repeatable script and run in CI/nightly against seeded state.
- Tenant purge/delete/restore behavior end-to-end including storage/blob cleanup and in-flight devices.

### F2. Failure-mode and performance engineering

- Audit and test error paths that cause cascading/retry amplification: SMTP failure, S3 outage, MySQL outage, expired server cert, disk full (fs), worker panic restart, rate limiting/purge loops. Add circuit-breaker/timeouts where needed.
- Performance smoke/load tests for hot paths (device sync manifest/status flow, deployment listing/admin device pages, large manifests, many concurrent SSE connections, enrollment bursts), with clear latency/throughput budgets and backpressure/timeouts tested. Track resource leaks (connections, temp files, SQLite connections) under long simulation.
- Observability: structured logs and metrics for state transitions, sync outcomes, cert expiry/rotation, worker runs, storage/depot errors; correlated IDs; health/readiness endpoints verifying dependencies and reporting worker last-success; audit log (also a product TODO) asserted in tests/sim.

### F3. Production verification and release gates

- Synthetic canary device/tenant (or staging deployment) continuously exercising enroll → sync → deploy → unenroll, plus alerting on convergence lag/cert expiry/error-rate SLOs.
- Staged rollout/canary for server changes and Android app with rollback verification; crash reporting for app/engine (with redaction rules) tied to stable error codes from `EngineError`/`Problem` already emerging in code.
- Release checklist/DRIs: which tests/fuzz hours/DST seeds must pass, memory/security review for auth/crypto/PKI changes, restore drill recency, dependency audit, reproducible/signed artifacts (already partially in release workflow).

---

## 9. Suggested sequencing (roadmap)

### Phase 0 — Foundations & quick wins (1–2 weeks)
- Add `Clock`/`Rng`/sleeper injection across domain, api-backend, engine, client; remove ambient time/rand from non-composition code; add CI guard.
- Add `proptest` + `cargo-fuzz` scaffolding and first fuzz targets (config resolver, enrollment URI/protocol serde, policy parser/conditions, storage key validation).
- Build in-process test harness for `api-backend` (router + SQLite + Fs + manual clock) and run CI with real MySQL and MinIO services to activate repo's MySQL conformance + new storage conformance suite.
- Write `Storage` conformance suite and fault-injecting wrapper; run against Fs/S3.
- Add cargo-deny/audit, panics/lint hardening for new code, input size/depth limits.
- Add test coverage/mutation baseline reporting (visibility only).

### Phase 1 — State machines and races (3–5 weeks)
- Extract explicit state machines for enrollment sessions, device lifecycle, certificate/PKI lifecycle, deployment lifecycle; migrate schemas with constraints; add exhaustive transition tests + SQLite/MySQL concurrency tests.
- Extract service core from HTTP handlers; add API authz matrix, cross-tenant isolation properties, OpenAPI/fixture contract tests, validation parity tests, client↔server interaction tests.
- Refactor PKI worker planning and add multi-worker/fencing/rotation tests; all PKI acceptance matrix tests.
- Make deployment creation/publish idempotent + crash-safe with fault injection.
- Materially improve pure-crate property tests (policy merge/conditions/manifest/evaluation properties).

### Phase 2 — Engine core and property/model testing (4–6 weeks)
- Split `Engine` into pure `EngineCore` decisions + persisted atomic state + effect executor; add crash-recovery, duplicate/reorder/lost-response, renewal/backoff/unenroll exhaustive tests; persistence migration tests.
- Build reference depot model + model-based random operation tests and linearizability tests for both SQL backends; add transaction rollback and migration tests.
- Fuzz crypto/token/certificate/CSR paths; add security property tests (tamper rejection, domain separation, authz).
- Implement storage/multipart crash/fault tests end-to-end (upload/download/resume).

### Phase 3 — Deterministic simulation (4–8 weeks)
- Build `mttx-sim` with virtual scheduler/clock, simulated server replica(s), faultable storage/network, simulated devices over `EngineCore`, seeded workload generator and replay artifacts.
- Encode continuous safety/liveness invariant checker; run named scenario library + nightly randomized seeds; add small exhaustive model-checking for lifecycle machines and loom for locks.
- Add migration/backup-restore drills and old/new compatibility tests; performance/load smoke tests and observability assertions in sim.

### Phase 4 — Ongoing production confidence
- Continuous fuzzing/DST seed corpora, mutation testing targets, canary/synthetic device, SLO/alert thresholds, incident→regression-seed workflow, periodic game days/restore drills, security review gates, audit log rollout.

---

## 10. Definition of “ready for production” (measurable exit criteria)

A production launch (even beta) should require all of:

1. **Determinism:** no direct ambient time/RNG in engine/server decision code; all tests deterministic and seed-replayable.
2. **State safety:** lifecycle transitions are exhaustive-tested and enforced by DB constraints/CAS; concurrency tests for one-time tokens, enrollment, deployment activation and PKI workers pass on SQLite and MySQL; no reachable illegal state found by exhaustive/model tests.
3. **Contract coverage:** every auth/tenant-scoped route has authz tests; cross-tenant isolation property passes; client/server contract and version-compat tests pass; CLI/server validation parity passes.
4. **Storage/DB resilience:** Storage conformance passes for Fs and real S3-compatible backend; fault-injection tests prove atomic `put_verified`/multipart behavior; Depot model-based + concurrency tests pass on both backends; migration tests pass from every released version.
5. **Fuzzing/property gate:** fuzz targets run clean for agreed duration with corpus in CI; property suites cover pure policy/config/declaration/crypto/protocol logic; no known panics on hostile input; mutation kill rate tracked.
6. **Engine reliability:** crash-recovery and duplicate/lost response properties pass; real-device test matrix (enrollment, sync, deploy, renewal, unenroll) and Android unit tests pass in CI.
7. **DST:** seeded randomized simulation runs at agreed scale in nightly CI with zero invariant violations; all scenario-library tests pass; failing seeds replay deterministically; safety/liveness invariants cover convergence, revocation, at-most-once, tenant isolation, cert validity, crash equivalence.
8. **Operations:** backup/restore drill verified; key-loss/rotation documented and tested; rolling upgrade compatibility verified; error/panic policy enforced; input limits/rate limits tested; observability and audit events emitted and asserted; canary/synthetic device and alerts live.
9. **Supply chain/release:** locked reproducible builds, dependency/vuln audit, SBOM/signing, documented rollback path and release checklist executed.

---

## 11. Concrete first tickets to open

1. Add `mttx-runtime` (or domain module) with `Clock`, `Sleeper`, `RngSource`; refactor `ApiState`, `Engine`, `Pki`, workers, client retry to use them; CI grep denies `Timestamp::now()` outside composition roots.
2. Add `proptest` and `cargo-fuzz` workspace config + first targets: config resolver, enrollment URI/protocol, policy conditions, storage key validation.
3. In CI, start MySQL service and set `MATTRAX_TEST_MYSQL_URL` so `depot/src/conformance.rs` runs for MySQL; add MinIO service for storage tests.
4. Create `crates/storage/tests/conformance` suite mirroring depot conformance; wire Fs + S3.
5. Build in-process API test harness helper (like `crates/api-backend/tests/android_dm.rs`'s `setup` but no TCP/TLS, manual clock) and port one handler (tenants/deployments) to authz matrix tests.
6. Write `EnrollmentSession` and `DeviceState` transition tables as pure enums/functions in `mttx-depot`/`mttx-domain` with exhaustive tests; add SQL CAS transitions + constraints.
7. Add invariant checker for persisted `DeviceRecord`/`EnrollmentSessionRecord` and property test all depot conformance outputs satisfy it.
8. Refactor PKI `ensure_*` into plan + apply; add single/multi-worker and lease-expiry/fencing tests with manual clock.
9. Split `Engine` sync/reconcile into pure decisions + effects; add crash-between-persist-and-effect simulation test using a fault-injecting `Platform`/store.
10. Add model-based depot property test with an in-memory reference model; run on SQLite and MySQL and fix first divergences.
11. Implement deployment publish crash/idempotency tests with failing storage/depot wrapper; add unique active-deployment constraint.
12. Prototype `mttx-sim` with one simulated device + one server replica + virtual clock, running enroll → sync → deploy → converge invariant; then expand.

---

## 12. Notes on effort and trade-offs

- Phases 0–1 deliver the largest immediate risk reduction for modest effort because the seams (pure crates, traits, conformance suite, manual clock) make tests cheap. Do not skip Phase 0 to build DST early — DST without determinism is flaky theater.
- Prefer refactoring toward explicit machines and pure cores over piling scenario tests onto current intertwined code; otherwise tests become brittle and miss interleavings.
- Keep the full fast suite (`cargo test --workspace`, property tests, in-process API tests) under a few minutes on PRs; run MySQL/MinIO/fuzz/DST/mutation in parallel CI jobs and nightly.
- Existing Android engine tests, depot conformance cases and the Android DM integration test are assets — keep them as smoke/regression tests and grow them from the new invariants rather than replacing them.
