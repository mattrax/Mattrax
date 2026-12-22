# 14. State machines

Depends on: 01 (the determinism seams in §8). Each machine lands with the part that owns its flow: 02 (approvals), 04 (tenants), 05 and 10 (devices and commands), 08 (CLI). It's written then, not in a separate pass afterwards.

The goal is that the code says what the system can do, in one place per flow, and the compiler refuses as much of the rest as it can. Today, flow state is spread across several places:

- nullable timestamps (`device_actions`);
- free-text columns: `apple_commands.state` holds raw device strings (`sql_impl.rs:5233-5260`);
- structs of `Option`s (`android-dm-engine/src/engine.rs:116-138`);
- `if` chains in handlers.

The rules that decide which change is legal sit next to the I/O, so auditing a flow means reading every handler that touches it. `crates/depot/src/lifecycle.rs` already sets out to be "one executable specification", but its `CommandState` is unused.

## The pattern

A flow with more than one stored state, or one that waits, is a **sans-IO machine**:

```rust
pub trait Machine {
    type State;   // the stored projection: an enum, one variant per state
    type Event;   // everything that can happen to it, including effect results and facts the shell read
    type Effect;  // everything it asks the outside world to do
    type Error;   // refusals, each mapped to an API error code

    fn step(state: Option<&Self::State>, event: Self::Event, cx: &Cx)
        -> Result<Next<Self>, Self::Error>;
}

pub struct Next<M: Machine> { pub state: Option<M::State>, pub effects: Vec<M::Effect> }
pub struct Cx<'a> { pub now: OffsetDateTime, pub entropy: &'a dyn Entropy }
```

- **`step` is pure.** It does no I/O, reads no clock and isn't `async`. Time and randomness come from `Cx`. `None` on either side means creation or deletion: a new device or command, a taken approval, a purged tenant.
- **Only `machine::run` builds a `Transition<M>`.** `run(state, event, cx)` calls `M::step` and wraps the result with the `from` it stepped from. `Transition`'s fields are private, and `run` is its only constructor, so a `Transition` always came out of the machine's own `step`. The depot writes a machine's state only through `apply(Transition<M>)`, and has no other method that writes it.
- **`apply` is compare-and-set on the whole projection.** It writes only if the row is unchanged since it was loaded:
  - every machine row has a `version INTEGER` column, incremented by each write, and SQL rows use `UPDATE … WHERE id = ? AND version = ?`, `INSERT` for creation and `DELETE … WHERE version = ?` for deletion, so a stale `from` (state or variant data) never overwrites newer data;
  - protocol counters that aren't machine state, Android's `request_sequence` and `manifest_token`, have their own columns outside the projection (part 10) and their own conditional update (`… WHERE request_sequence < ?`) that doesn't touch `version`. So two requests can't both pass the sequence check, and device requests don't conflict with machine transitions;
  - approvals use `ephemeral_update` with the value's SHA-256, or `ephemeral_take`.
- **A shell runs it.** The shell is the server handler, the Android engine, the `mttx` binary, or the test world. It loads state, reads any facts the event needs, calls `run`, applies, and carries out effects. It makes no decisions of its own.

### Requests that touch several machines

Most real requests step more than one machine, so the rules are:

- **One transaction may apply several transitions**, of the same or different machines. A conflict on any of them rolls the transaction back, and the shell retries the whole request from loading. For example:
  - Android completion: the approval isn't taken (part 05), so it's a fact read into the event. A retry after the approval expired still succeeds, because completion first returns an `enrolled` device created by the same approval (part 05). A retired device's key is refused, since `Unenrolled` and `Revoked` have no way out. The Device step `_ → Enrolled` runs only when no device exists for `(tenant, key)`. A retry finds the existing row and, if it's `enrolled` with the same `approval_id`, returns it with no transition. Any other row is `device-retired`.
  - Apple check-in: the Device, the finishing `AppleCommand` and its linked `DeviceAction`, the next `AppleCommand` `Queued → Delivered`, and any pending sync `DeviceAction` (`CheckedIn`).
  - CLI `/oauth/token`: the Approval take, plus the session insert, which isn't a machine.
- **Aggregates are facts in the event.** `step` can't see other rows, so the shell reads them inside the transaction and passes them in, for example the tenant's device count, read under the tenant-row lock (part 05).
- **When the outside world answers first, its answer is an event.** Where a part already calls out before writing, the shell makes the call and steps with the result:
  - an IdP refresh (part 02);
  - Cloud Services on purge (part 06).

  No intermediate state is stored for these.

- **The response is built after the last commit.** It comes from the committed state and the effect results.

### Effects

Effects are values: `SendPush`, `Respond`, `ScheduleWake`, `PlatformCall`, `HttpRequest`, `Sleep`, `Print`.

- **The shell runs them after commit**, so an effect never runs for a state change that rolled back.
- **A lost effect is re-derived from state.** A replica can crash between commit and send, so every effect that must eventually happen is also implied by state, with a marker that says when it's due:
  - **Apple:** a `DeviceAction` in `Queued` or `Delivered`, or a device in `Unenrolling`, whose `last_woken_at` (variant data) is older than 15 minutes, gets an APNs push. Sending updates `last_woken_at` through a transition, so an offline device is pushed at most once per interval.
  - **Android:** there's nothing to push. Pending actions and an unenroll are delivered on the device's next stream connect or sync, which part 05 already does.
- **A sweep re-derives them.** A leased `sweep::run_once` job, in the same pattern as purge and the heartbeat (part 01 §8), runs every minute and sends the due Apple pushes. The test world runs it as an action (part 13).

### Making invalid states and transitions unrepresentable

- **Stored state is a sum type.** Each variant carries exactly the data that state has: `DeviceAction::Failed { code, at }`, never a row with both `failed_at` and `completed_at` set.
  - In SQL, a `state` column with a `CHECK` on its values, plus the variant's data in typed columns where queries filter on them, or in the row's JSON column otherwise: `platform_state` for devices (part 10), `state_data` for commands.
  - Loading a row that doesn't parse into a variant is a depot error, never a default.
- **Typestate inside `step`.** Each variant is its own type, with transitions only where legal: `Approval<SignedIn>::approve(self, typed_code) -> Result<Approval<Approved>, Deny>`.
  - `step` matches the enum once, then calls methods. An event that arrives in the wrong state is a runtime refusal in that `match`. Typestate stops the code inside `step` from making illegal moves; it doesn't stop requests arriving.
  - Methods take `self` by value, so a consumed state can't be reused.
- **Proof values.** A check that establishes a fact returns a value that only it can build. Code that relies on the fact takes the value. The private constructors (`__from_*`) are enforced across crates by the existing clippy `disallowed-methods` rule.

  | Proof                 | Built only by                                                                                                        | Taken by                                                                                                                                         |
  | --------------------- | -------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
  | `Authorized<P>`       | The access check for permission `P` (part 03)                                                                        | Handlers that need `P`. `P` is a zero-sized type generated from the catalogue in `crates/domain`, so a handler's signature states what it needs. |
  | `VerifiedToken`       | The bearer token check (part 03). It carries the token provider as a value, because issuers come from configuration. | `Caller::__from_bearer`                                                                                                                          |
  | `VerifiedAssertion`   | The SAML response check, after the replay record is inserted (part 02)                                               | Session creation from SAML                                                                                                                       |
  | `DeviceAuthenticated` | The device signature or certificate check (part 05)                                                                  | Every machine event a device sends                                                                                                               |
  | `System`              | The `run_once` jobs (purge, heartbeat, sweep)                                                                        | Writes that no caller makes                                                                                                                      |

  A proof shows that the check ran, not that its logic is right. That's what the properties in part 13 test.

### `crates/machine`

A small crate of our own. `typestate` is archived. `statig` and `rust-fsm` model in-memory, event-driven machines whose handlers do I/O. Neither fits state that lives in a database row and is stepped by whichever replica gets the request.

It provides:

- **The basics:** `Machine`, `Next`, `Cx`, `Transition` and `run`.
- **`transitions!`.** Each machine declares a table next to its `step`, with rows of the form `from --event--> to` (`_` for none). From the table come:
  - `M::allowed(from, to)`;
  - a Mermaid diagram in the machine's rustdoc;
  - a property test that every transition `step` returns is a row, and that every row is reached.

  The table is the reviewed specification.

- **`#[derive(StoredState)]`** for the `state`/`state_data` encoding. `as_str`, `parse` and the `CHECK` list are generated from the enum, and a migration test checks both migrations match.

## The machines

### Server

| Machine          | States                                                                                                                                                                                                                                                                                                                                                                                  | Replaces                                                                                                                            | Owner  |
| ---------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- | ------ |
| **Approval**     | `_ → Pending → SignedIn → Approved`. A deny (including a wrong code) and the CLI's take are `→ _`. Expiry is the row's `expires_at`, enforced by `ephemeral_get`.                                                                                                                                                                                                                       | The CLI and enrollment approval logic, stored in `ephemeral_values` (part 02)                                                       | 02     |
| **Tenant**       | `_ → Active ⇄ Deleted → _`. The purge event carries the link outcome from part 06: `NoLink`, `LinkRevoked` (the call is skipped), `Unlinked` (`DELETE tenant-links/me` succeeded, or Cloud Services says the link is already revoked) or `Failed`. Purge proceeds on the first three. On `Failed` it's refused, and the next purge run tries again.                                     | The delete, restore and purge handlers                                                                                              | 04     |
| **Device**       | `_ → Enrolling` (Apple only, until `TokenUpdate`) `→ Enrolled → Unenrolling → Unenrolled`, `Unenrolling → UnenrollUnconfirmed` (Android only), any → `Revoked`. Apple device-channel facts (push token, magic, unlock and bootstrap tokens, `last_woken_at`) are data of the variant, stored in `platform_state` (part 10). Per-platform legality is a row condition in `transitions!`. | `DeviceState` and `AppleDeviceState` (`depot/src/android.rs:71`, `depot/src/apple.rs:9`), over the merged `devices.state` (part 10) | 05, 10 |
| **DeviceAction** | `_ → Queued → Delivered → Acknowledged → Completed`, or `Failed { code }`, or `Cancelled` (only from `Queued`). Events: `Delivered`, `Acknowledged(outcome)`, `Failed`, `Cancel`, and `CheckedIn`, which completes a sync.                                                                                                                                                              | `device_actions`' five nullable timestamps (`sql_impl.rs:3312-3579`). It finishes the unused `CommandState` in `lifecycle.rs`.      | 05, 10 |
| **AppleCommand** | `_ → Queued → Delivered → Done(outcome)`. `NotNow` is `Delivered → Queued`.                                                                                                                                                                                                                                                                                                             | `apple_commands`' free text (`sql_impl.rs:5233-5266`)                                                                               | 05, 10 |

About the two command machines:

- **`DeviceAction` is what admins see, on every platform.** `AppleCommand` is the Apple protocol queue. An `apple_commands` row has an optional `device_action_id`. When an `AppleCommand` changes state, the shell steps its linked `DeviceAction` in the same transaction with the matching event (`Delivered`, or `Acknowledged`/`Failed` from the outcome). Each row has its own `state` and its own compare-and-set. Android actions have no `AppleCommand`: the sync request delivers and acknowledges them directly (part 05).
- **Sync has no Apple command** (`device_actions.rs:372`). A pending sync `DeviceAction` completes on the device's next check-in, through the `CheckedIn` event, which replaces the special case in `mdm.rs:58-66`.
- **Apple status strings are parsed once.** They become `CommandOutcome` at the protocol edge.
- **`state` is the source of truth.** The timestamp columns stay only as history, written by the same transition.

**Not machines:**

- **Deployments.** Part 04 derives a deployment's status from `tenants.active_version` and `deployment_activations`. One activation changes the tenant pointer, `tenant_grants` and the domain together (decision 9). Activation stays a pure function, `activate(tenant, target) -> Activation`, applied with compare-and-set on `active_version`.
- **Sessions.** Part 02 keeps one stored bit (`revoked_at`), plus `claims_checked_at` and the refresh marker. Expiry is checked per tenant.
- **Links.** Part 06 has two states (`active | revoked`), deletes on unlink, and calls Cloud Services before every write. That's already the "answer as an event" rule above, in `apply_signed_result`.
- **Apple user channels.** Their `configured` column stays as it is.

### Device side: the Android engine

`android-dm-engine` becomes `Agent: Machine`, with the engine as its shell.

- **State.** `Unenrolled`, `Enrolling(EnrollFlow)`, `Enrolled { … }`, `Unenrolling`, `Wiped`.
  - `EnrollFlow` is `Discovering → AwaitingApproval { approval_id, user_code, expires_at } → Completing`.
  - This replaces `PersistedState`'s `Option` fields and `pending_enrollment` (`engine.rs:94-138`), and the `sync_in_progress` flag.
- **Events.**
  - Today's `Intent` and `OsEvent` (`model.rs:157,197`).
  - `HttpResponse` and `PlatformResult`.
  - `StreamMessage`, for server-sent wake events.
  - `Timer`.
- **Effects.**
  - `HttpRequest`, already encrypted by the pure `envelope.rs`.
  - Every `Platform` call (`platform.rs:399`).
  - `Schedule` and `Notify`.
- **The shell** (`engine.rs`) keeps:
  - its runtime, the rustls transport (`http.rs`) and the store;
  - the SSE stream, whose messages arrive as events;
  - the lifecycle atomics (`started`, `stop_requested`, `sse_running`, `engine.rs:147-152`), which aren't persisted;
  - the JNI surface (`EngineHost.kt`), unchanged for Kotlin.

  It persists the whole agent state as one JSON value after each transition, before running effects.

- **One DPM ledger, written before the change.** Today there are two ledgers: `PersistedState.ledger` and the Kotlin `EffectLedger` (`DpmAdapter.kt:87-301`, `Support.kt:36`). The Kotlin one goes, and the agent's ledger is the only record. Before each `dpm_apply` effect, the agent records a pending entry holding the previous value, and that entry is committed first. Apply and release are idempotent, and at startup the agent reconciles pending entries against what the platform reports. A crash can't lose the record needed to release a restriction at unenroll.
- **Pure code already in the engine stays pure:** `evaluate_manifest` and `finalize_statuses` (`engine.rs:2282,2450`).
- **Kotlin keeps only UI state.** `Snapshot` becomes a sum type mirroring the agent state. `MdmApp.kt` renders it with an exhaustive `when`, so a new state doesn't compile in Kotlin until it has a screen.

macOS and iOS are managed through Apple's own MDM client, so their flows are the server-side **Device**, **DeviceAction** and **AppleCommand** machines. `apps/mattraxd` is a stub today. When it gains logic, it follows the same pattern: an `Agent` machine with a shell.

### CLI and server flows

The CLI's multi-step commands are conversations with the server: sign-in, init, link, deploy, approve. Today each side encodes its half separately, and the two halves are joined by strings. For example, `mttx deployment approve` matches `api.problem.code == "unacknowledged-warnings"` (`apps/mttx/src/commands/deployment.rs:296`), and the server picks which optional fields to fill. A renamed code or a new branch compiles on both sides and fails at runtime. Three things change.

#### 1. Typed errors and a typed client on the existing endpoint constants

`mttx-api` already defines every endpoint once, as a `ruse::Endpoint<In, Responses, Err, With<Group, (Middleware,)>>` constant, for example `CREATE_TENANT` (`crates/api/src/lib.rs:358`) and `APPROVE_DEPLOYMENT` (`:652`). The server registers these constants with `.handle_with` (`handlers_tenants.rs:51`, `handlers_deployments.rs:636`), and `ruse-openapi` builds the OpenAPI document from them. Path parameters, query, headers, non-JSON bodies, redirects and SSE are already part of `In` and `Responses`. What's missing is on the error side and the client side:

- **Each endpoint's `Err` slot becomes its own enum**, serialised as problem+json tagged by `code` (`ApproveDeploymentError::UnacknowledgedWarnings { issues }`, `ApproverLockedOut`, `DomainUnverified`, `DomainTaken`, `NotFound`). It replaces the single `Problem { code: String }` (`lib.rs:53`). Shared errors (`session-expired`, `forbidden`, validation) are one `CommonError` that every enum includes. The OpenAPI document lists each endpoint's codes.
- **The proof goes in the middleware tuple.** It's the same place as today's `AdminOrScope<TenantsWrite>`, and the access extractor produces `Authorized<P>`, `TenantCreator` or `DeviceAuthenticated` for the handler.
- **The client calls by constant.** `client.call(&CREATE_TENANT, input)` returns `Result<Response, CallError<Err>>`, built from the constant's path template and types. It replaces the raw paths in `crates/client/src/client.rs:274`.
- **Branches are sum types, not optional fields.**
  - `CreateTenantResponse` is `Created { tenant } | AwaitingApproval { tenant_id, approve_url, expires_at }` (part 04's two server modes).
  - `TenantView.link` is `None | Active { … } | Revoked`.

  A new branch on the server is a compile error in every CLI match until it's handled.

- **Version skew.** Every response and error enum has a `#[serde(other)] Unrecognised` variant for a newer server. The CLI maps it to "upgrade mttx", never to a guess.

#### 2. CLI flows are machines whose events are typed responses

Each command that waits on the server or persists progress is a machine in `mttx-client`. Its events are the typed `Response`/`Error` of the endpoint it just called. So the `match` in `step` covers exactly the outcomes the server can return, and the compiler checks it.

| CLI machine  | States                                                                                                                                                                                                                                                                                                                                                 | Server side                                                                                                |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------- |
| **`SignIn`** | `Starting → AwaitingApproval { user_code, approve_url, interval, expires_at } → Granted { token, jkt } → Saved`, or `Gone`. A deny, a wrong code and expiry all delete the approval (part 02), so `/oauth/token` reports one outcome.                                                                                                                  | **Approval**                                                                                               |
| **`Init`**   | `CheckingPath → ReadingHealth → SigningIn(SignIn) → CheckingCreator → AskingName → Reserving` (writes the pending file) `→ Creating → AwaitingLink { tenant_id, approve_url, expires_at }` (Cloud Services on only) `→ Exporting → Writing → Done`, or `WrongIdentity` (the stored sign-in isn't the requester: it prompts a sign-in as the requester) | `TenantCreator`, the link callback that creates the tenant (part 06), **Tenant**, the configuration export |
| **`Link`**   | `Starting → AwaitingApproval { approve_url, expires_at } → Linked`, or `TimedOut` at the `state` expiry. The server keeps nothing while the CLI waits, so there's no separate "refused".                                                                                                                                                               | The link endpoints and callback (part 06)                                                                  |

- **Composition.** A machine can embed another as a state, as `Init` embeds `SignIn` here. `crates/machine` provides `Embed`, which maps the child's events in and its effects out. Every waiting state uses `Wait` for its polling, interval and deadline, so polling is written once.
- **Commands that neither wait nor persist aren't machines**, following the rule in "What doesn't become a machine":
  - `deployment create`, `deployment approve`, `logout`, `tenant delete`/`restore`, `unlink`, `apns setup`, `tenants list`.
  - They're plain sequences of `client.call`. The typed responses and errors cover their outcomes: `deployment approve` matches `ApproveDeploymentError::UnacknowledgedWarnings` to offer `--force`.
  - In the sim, the CLI actor drives them through the same typed client.
- **Effects:**
  - `Call<E>` (typed);
  - `OpenBrowser`, `Prompt`, `Print`, `Sleep`;
  - `WriteFile` and `RemoveFile`, through a `Files` seam so the sim gives each CLI actor an in-memory filesystem;
  - `SaveCredential`.

  Prompt answers come back as events. In the sim, the CLI actor's answers are generated choices.

- **Typestate and proofs on the CLI side.** `Init` can only write a configuration file from `Init<Exported>`. The file's contents are an `ExportedConfig`, which only the decoder of the export response can build. So `mttx init` can't write a file the server didn't produce. `SaveCredential` takes a `Granted`, which only the token response's decoder builds.

#### 3. Resuming after an interruption

Modelling the flows as machines with a crash point after every effect exposed a real bug. If `mttx init` is interrupted after `POST /tenants` and before it writes the file, the tenant exists, or will once the browser approval completes. Running `mttx init` again then creates a second tenant, and the first is orphaned. A dropped response does the same in both server modes. The fix:

- **The CLI chooses the tenant ID and records it first.** In `Reserving`, `Init` generates `tenant_id` (a ULID from `Entropy`) and writes `<config>.pending` with the server, the name, `tenant_id`, the requester's subject, and later `approve_url` and `expires_at`. Only then does it call `POST /tenants {tenant_id, name, return_to?}`.
- **Creation is idempotent on `(tenant_id, requester)` in both modes.**
  - If the tenant exists and its genesis actor is the requester, the response is `Created`, in both modes.
  - If it exists under someone else, the response is `409 tenant-id-taken`.
  - If it doesn't exist: without Cloud Services, it's created. With Cloud Services, the response is `AwaitingApproval` with a fresh `approve_url` whose `state` carries `tenant_id` (part 06). A conflict is caught at the callback, which creates the tenant only if the ID is free, redirects as success if the requester's tenant already exists, and refuses otherwise.
- **Expiry never discards progress.** When `expires_at` passes without the tenant appearing, `Init` calls `POST /tenants` again with the same ID. It gets `Created` if the approval completed at the last moment or the poll response was lost, and a fresh `approve_url` otherwise. Only `mttx init --abandon` deletes the pending file.
- **Running `mttx init` again resumes.** With a pending file, `Init` skips to `Creating` with the recorded ID, so a repeat is harmless, and then continues. If a configuration file already exists with the same `tenant.id`, the earlier run finished: the pending file is deleted and `init` reports done. - **The write order is fixed.** The configuration is written atomically (temporary file, then rename) together with `AGENTS.md`, and only then is the pending file deleted.
- **`Link` treats `link-active` as success.** If an earlier run's approval completed, running `mttx services link` again reports the tenant as linked. Today that's refused as an error.
- **`SignIn` needs nothing.** A new run starts a new approval, and the old one expires (part 02). A crash after the token is issued but before it's saved leaves a session nobody holds, which ages out under `max_session_age`.

#### Cross-side properties

These are checked by `machine::sim` (safety after every step, liveness after `Heal`) in the part 13 world, with CLI actors running these machines:

- **The CLI never claims what the server doesn't have.** These are checked at the moment the CLI machine enters the state, not after every later step, because later expiry, revocation or deployments can legitimately change them:
  - `SignIn::Saved` implies the server holds an unrevoked session for that identity, bound to the saved key's `jkt`, and accepted on every replica.
  - `Init::Done` implies the tenant exists, the configuration file's `tenant.id` and `tenant.server` match it, the file equals deployment 1's export, and the caller can approve deployments in it.
  - `Link::Linked` implies the link is `active` on the server and in Cloud Services.
  - A successful `deployment approve` response implies the version is the tenant's `active_version` at that moment.
- **No orphaned tenants (liveness).** After `Heal`, every tenant created by a CLI actor is named by that actor's configuration file or pending file. An actor that ran `--abandon` is exempt.
- **No orphaned self-hosted links (liveness).** After `Heal`, every self-hosted link Cloud Services holds as active has a matching server row. A hosted orphan is exempt: it bills nothing without heartbeats. The orphaned-billing case is a link completed at Cloud Services but never written on the server, which `crash_after_commit: 0` produces. Two things recover it:
  - the browser actor may retry the callback, which works because the key is re-derived and `complete` is idempotent (part 06);
  - otherwise Cloud Services' daily cron revokes any self-hosted link that has never sent a heartbeat within 72 hours of completion, so within 96 hours (part 07).
- **Links agree in both directions (liveness).** After `Heal`, a link is `active` on the server exactly when it's `active` in Cloud Services. The server learns about a dashboard or cron revoke from its next heartbeat. Part 13 checks the per-step part: same key, and Cloud Services never `active` where the server revoked or deleted.
- **No silent force.** A deployment with warnings is active only if some approval of it carried `force`.
- **Typed errors only.** Every non-2xx response in the world decodes into its endpoint's `Error` or a shared error. Nothing decodes as `Unrecognised` between components built from the same commit.

#### `Wait`

`Wait` is the generic poll machine: `Polling { interval, deadline } → Done(outcome) | Failed`. It replaces the loop in `apps/mttx/src/signin.rs:152-161`. On `session-expired` from any command, the CLI runs `SignIn` again. There's no credential machine, because part 08 removes refresh.

## Simulation: `machine::sim`

Machines make the whole system's nondeterminism explicit. Every interaction between components goes through an effect:

- a device's `HttpRequest`;
- the server's `SendPush` or its call to an IdP or Cloud Services;
- the CLI's `Http` and `Sleep`;
- a timer.

Every state change goes through `run` and `apply`. These boundaries are where real systems go wrong: messages are lost, duplicated, delayed or reordered, and processes crash between saving and acting. So the simulator works **at the effect boundary**. It does nothing per flow; one generic fault model covers every machine, including machines added later.

`crates/machine` gets a `sim` module behind a `sim` feature, used only by tests. It's generic and knows nothing about Mattrax. `crates/sim` (part 13) builds the Mattrax world on it.

### The world

- **Nodes.** A node is a shell plus the state it owns. Examples: an Android `Agent` and its persisted state, a CLI, a server replica (its handlers, with the shared depot), a fake IdP, the Cloud Services fake.
- **The network.** Effects between clients and the server don't run straight away. Client requests and server responses become **messages in flight** on a network the simulator owns. The clients are devices, CLIs and browsers. Post-commit server effects (`SendPush`, wakes) are messages too. A request and its response are separate messages, so either can be dropped, delayed or duplicated.
- **Calls a handler waits on resolve within the step.** A server handler that calls out before writing awaits the answer inside `oneshot`: an IdP refresh, Cloud Services on purge or link, `apns/sign`. A parked handler would break part 13's quiet rule. So the delivery offer fixes those calls' fate up front, for example "deliver `cli-1 POST /tenants`; the Cloud Services call times out", and the fake answers within the same step.
- **Timers.** `Sleep`, `Schedule` and expiries are pending timer events on the shared virtual clock (part 13).
- **Offers.** Before each step, `machine::sim` computes `offers(&World) -> Vec<Offer>` from the world's state, so only possible things are offered. Each offer has a stable label and an optional generator spec for its payload. Kinds of offer:
  - deliver a message, with the fate of any calls the handler waits on and an optional crash flag;
  - drop, duplicate or delay a message;
  - fire a due timer;
  - inject an outside event (part 13's action list);
  - restart a node;
  - `Heal` (below).

  `apply(offer, payload)` performs the chosen one.

- **Concurrent steps.** A concurrent step is a `tear` round of up to three offers, for example two deliveries to different replicas. They're interleaved at `.await` points by `StepScheduler` (part 13).

### Faults, all generic

| Fault                                                | Where                  | What it finds                                                                                         |
| ---------------------------------------------------- | ---------------------- | ----------------------------------------------------------------------------------------------------- |
| Drop a request                                       | Network                | Retries and timeouts                                                                                  |
| Drop a response after the server committed           | Network                | Idempotency: the client retries a request that already took effect                                    |
| Duplicate a message                                  | Network                | Single use, idempotent completion                                                                     |
| Reorder messages                                     | Network                | Stale writes, out-of-order acknowledgements and webhooks                                              |
| Delay past an expiry                                 | Network and clock      | Approvals expiring mid-flow, sessions too old, token lifetimes                                        |
| Partition a node                                     | Network                | IdP, Cloud Services or database outages                                                               |
| **Crash after commit, before effects**               | `run`/`apply` boundary | Effects that are lost unless state implies them, which the sweep must recover (see "Effects")         |
| **Crash after persist, before effects**, on a device | Agent shell            | The DPM pending-entry and reconciliation path                                                         |
| Restart a node                                       | Any                    | Recovery from persisted state only. In-memory state is gone, so the node rebuilds from what it saved. |

**Crash points use one hook per kind of shell**, not one per flow, because the boundaries are explicit:

- **Server.** A delivery offer can carry `crash_after_commit: k`. The depot's commit wrapper counts this request's commits. After the k-th, it aborts the request task and cancels the `ApiState::spawn` work the request queued. The client sees no response. k ranges over the commits the request makes, so retry loops and call-then-write flows are covered. `k = 0` means after the calls the handler awaited, before its first commit. For example, the link callback after `complete` succeeded at Cloud Services.
- **Agent and CLI shells.** `machine::sim` runs their effects itself, so a crash flag stops the shell after it persists state and before it runs effects.

### Two kinds of property

The types already guarantee what's local to one machine: illegal states and illegal moves inside `step`. The simulator hunts for what the types can't express, which is the relationships **between** machines, nodes and time.

- **Safety: checked after every step.** Part 13's system properties, plus cross-machine ones that only exist with machines on both sides:
  - **One action, one execution.** A `DeviceAction` the server shows as `Completed` was executed by the device exactly once. One that shows as `Failed` or `Cancelled` was executed zero times or reported. The device's `Platform` fake counts executions.
  - **The device never leads the server.** An Android `Agent` is never `Enrolled` in a tenant where the server has no `Enrolled` or `Unenrolling` device with its key.
  - **Every DPM change can be released.** For every restriction the fake device holds, the agent's ledger has an entry that releases it.
  - **No action is executed after unenroll or wipe.**
- **Liveness: checked after healing.** Once a trial reaches its step limit (from `TestInfo`), `Heal` is the only offer. After it runs, there are no more offers, so the trial ends. `Heal`:
  1. stops injecting faults;
  2. delivers every message in flight;
  3. advances virtual time from one due timer or job to the next, firing it, running the due `run_once` jobs (purge, heartbeat, sweep) and `sim::services`' daily cron, and delivering the resulting messages, until a horizon of 97 hours.

  The horizon covers every **recovery constant**, the longest time the system takes to repair itself. These are reviewed constants, listed in `sim/src/recovery.rs`, and lengthening one past the horizon fails a test:
  - Apple re-push: 15 minutes;
  - Android sync: 60 minutes (`android-dm-engine/src/engine.rs:50`);
  - heartbeat: 1 hour (part 06);
  - Cloud Services' orphaned-link revoke: 96 hours, which is 72 hours with no heartbeat ever plus up to one daily cron period (part 07).

  Periodic work never stops on its own, so healing doesn't wait for "nothing changes". Jumping from timer to timer keeps the horizon cheap. The liveness predicates must hold by the horizon.

  Then "eventually" properties must hold:
  - Server and device agree on enrollment.
  - Every `DeviceAction` for a reachable device is terminal.
  - An unenrolled Android device holds no DPM restrictions.
  - Every Apple device with a due action was pushed.
  - Links agree between the server and Cloud Services (part 13).

  A trial where they don't hold by the horizon fails as `no-convergence`. This catches flows that are safe but stuck, such as a lost push nobody re-sends, or an approval that can never complete.

### How it uses `tear`

`tear` offers its choices up front and picks one before each step. Nothing can call back into it in the middle of an action. So `machine::sim` is built around offers, not callbacks:

- **Drivers.** A driver picks from `offers` and supplies the payload. There are two:

  | Driver                                       | Use                                                                                                                                                                                                                       |
  | -------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
  | **The `tear` adapter** (`crates/sim`'s host) | Search. It maps each offer to a `Choice`, with generator specs mapped to `g::*`, so `tear` generates, shrinks and replays. A failure shrinks to the fewest messages, faults and events. `tear view` shows the shrunk run. |
  | **A recorded trace**                         | Regressions under `cargo test`, without `tear` or `tear-host`.                                                                                                                                                            |

  Because `tear` stays behind one adapter, as part 13 requires, replacing it means writing one new driver.

- **What a trace records:**
  - the seed, for `Entropy`;
  - each chosen offer's label and its drawn payload;
  - each `StepScheduler` pick inside a concurrent step, labelled by action kind, so races replay too.
- **Labels come from content.** A label is built from the actor, the route or effect kind, and a per-actor sequence number, for example `deliver cli-1#3 POST /tenants`. Labels never use global message counters, so a trace survives the model emitting one more message elsewhere.
- **Replay fails loudly.** If a recorded label isn't on offer, or matches more than one offer, the replay fails and names the label. The trace is then re-recorded from the shrunk `tear` run, or replaced by a unit test.

### Single machines

Each machine's `Event` implements `tear-pbt`'s `Arbitrary`. A property test in `crates/machine` takes an arbitrary `Vec<Event>` as its input, independent of state, and runs it through `run` from the empty state. After each event it checks the machine's invariants and its `transitions!` table. Events that arrive in the wrong state are refusals, which the test also checks. Because the input is one generated value, this is an ordinary property test with no history, under `cargo test`. It's where each machine's rules are tested deeply and fast before the whole world runs.

### What each layer checks

| Layer                           | Finds                                                                                               |
| ------------------------------- | --------------------------------------------------------------------------------------------------- |
| Types                           | Illegal states and moves inside one machine                                                         |
| Single-machine runs             | Wrong rules in one machine's `step`: refusals, edge events, expiry                                  |
| `machine::sim` world            | Wrong interactions: lost or duplicated messages, crashes between commit and effect, races, liveness |
| Part 13 request-path properties | Wrong decisions: access evaluation, CSRF, secrets in responses                                      |

Changes to part 13:

- The world's devices, CLI, IdPs and Cloud Services talk through the simulated network, not by direct calls.
- The healing phase and `no-convergence` are added.
- Regressions are choice traces.
- The two machine properties stay: the apply log, and stored state parsing.

## How the world uses the machines

- **The whole-system world records every `apply`.** The sim's depot wrapper logs each applied `Transition` (machine, `from`, `to`, event kind). Two properties check it:
  - every applied transition is a row of its machine's `transitions!` table;
  - every row in the post-step snapshot parses into its machine's enum.
- **The Android engine joins the world.** The sim runs the `Agent` machine with its own shell:
  - `HttpRequest` effects become network messages to a replica;
  - `Platform` calls go to a fake device that keeps DPM state and counts executions;
  - wakes: the sim reads each replica's wake source in `ApiState` directly, and turns each wake into a network message to the device. The real SSE handler (`management/device.rs:443-504`) is outside the world and covered by the Android journey (part 13).

  This replaces `crates/testkit/src/android.rs`. The engine's real shell stays outside the world.

- **The system properties in part 13 all stay.** The types narrow what the code inside `step` can do. They don't replace tests of what requests the system accepts, or what the access evaluation decides.

## Rules

Added to the target `AGENTS.md` (part 00):

- A flow with more than one stored state, or one that waits, is a `Machine`, and its `transitions!` table is the reviewed specification.
- `step` is pure. Shells make no decisions.
- State is written only through `apply(Transition<M>)`.
- A check that establishes a fact returns a proof value, and code that relies on the fact takes it.

## Verification

- Each machine's sequence property test and `transitions!` test pass.
- The two whole-system properties pass in `crates/sim`.
- The depot traits have no method that writes a machine's state except `apply`.
- The `CHECK` lists in both migrations match the `StoredState` enums.
- The Android app builds with the sum-type `Snapshot`, and every agent state has a screen.
- A crash test in the engine kills the shell between a pending DPM entry and its apply, and between apply and the result. After restart, reconciliation releases everything at unenroll.

## Usage

You should aim to refactor as much of the Rust logic for all components to be state machines defined on this paragigm. You will find bugs this way which you should fix. I want this for Android/Apple MDM, tenant flows, CLI flows, etc. I want to aim for bug-free software and this is one way we can get towards it without heaps of unit tests which miss edge-cases. I want to avoid edge-cases by encoding the behaviour in the type-system of the implementation as much as possible!!!!!
You can use DeepSeek V4.1 Flash subagent to identify more places to refactor to state machines.
