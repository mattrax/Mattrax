# Audit log

Closes [#1117](https://github.com/mattrax/Mattrax/issues/1117): a tenant audit log with API, CLI and UI.

The log records every change, administrator action, sign-in, sensitive read and MDM check-in, with who made it and where from. It has a filter syntax that is strong enough for security review and for agents debugging device state.

## Decisions

| Question | Decision |
| --- | --- |
| Storage | Append-only `audit_events` table in the depot (SQLite/MySQL). |
| Write guarantee | Always transactional and fail closed: no action, check-in or sensitive read happens without its event. |
| Check-in detail | Typed structured summary per platform (message type, command, status, error chain, declaration deltas, changed facts). No raw bodies. |
| Retention | Per tenant: `tenant.audit.retention` in `mattrax.yaml`, default `90d`, range `1d` to `3650d`. |
| Filter syntax | GitHub-style query string parsed into a typed AST, over indexed fields and typed payload keys. |
| IP / location | `MATTRAX_TRUSTED_PROXIES` and `MATTRAX_CLIENT_LOCATION_HEADERS`. No GeoIP database. |
| Event families | Admin mutations, device protocol, auth, sensitive reads, server-level (attached to their tenant). |
| Untenanted events | Attached where a tenant is known; otherwise only traced. |
| Delivery | API, `mttx audit list/get/tail`, web UI page, SSE stream. |
| SSE | Each connection polls the depot with a 10s overlap window and per-connection dedupe. No shared or in-memory state across requests or replicas. A follow-up issue tracks proper pub/sub delivery. |
| Permission | New `audit:read`, granted by `administrator`. |
| Reading the log | Reads of the audit log are not audited. |
| Concept | "Audit event" is added to `AGENTS.md` Concepts. |
| Authorization | Grants (type-level proofs) down to the depot, built before the audit storage; see "Authorization in the type system". |
| Docs | New `docs/management/audit-log.md` (query syntax, event kinds); new env vars in `docs/self-hosting.md`. |

## Authorization in the type system

Planned before the audit depot work, and delivered in the same PR. Inspired by [dacquiri](https://github.com/resyncgg/dacquiri), but with no macros.

### Why

- **Callers carry too much.** A route names one requirement (`InTenant<SecretsWrite>`) and `TenantLayer<R>` checks it at runtime. The handler then gets a `TenantCaller` that holds every permission the caller has, plus a `TenantId` it can freely swap.
- **The depot trusts its arguments.** Depot methods take raw `&TenantId` and `&Actor`. Nothing stops a read route from writing, a handler from acting on another tenant (IDOR), or an audit actor from being made up.
- **The documented proofs don't exist.** `AGENTS.md` names proofs (`Authorized<P>`, `DeviceAuthenticated`, `System`) that are not in the code.

### Decisions

| Question | Decision |
| --- | --- |
| Enforcement depth | Down to the depot. Every tenant-scoped depot read and write takes the matching proof. The tenant and actor come from the proof, never from loose arguments. |
| Resource binding | In v1, for devices, deployments and secrets: `Grant<P, On<Device>>`. |
| Principals | One model for identities, devices and system tasks. |
| Minting | Only the authority, which owns both the check and the mint, can create a proof. Tests use a feature-gated minter. |
| Location | A generic crate in this repo (`crates/grant`), plus Mattrax bindings (`crates/authz`). Upstreaming to `ruse` (as `ruse-authz`) comes later. |
| Composite requirements | Tuples mean all of; `AnyOf<(…)>` means any of; named markers stay. |
| Macros | None. Tuple impls (up to 4) and `Implies` impls are written by hand. |
| Sequencing | Authz first, then the audit depot and instrumentation, building on the proofs. One PR. |

### Generic core: `crates/grant`

No Mattrax types. The `ruse` glue sits behind a `ruse` feature.

```rust
/// A permission or capability, as a type.
pub trait Capability: 'static { const NAME: &'static str; }

/// What a route or operation demands, checked against a principal's set.
pub trait Requirement<Set>: 'static { fn check(set: &Set) -> Result<(), Denied>; }
// impls: every Capability, (A,), (A, B), (A, B, C), (A, B, C, D), AnyOf<(A, B)>, …

/// `Self` being satisfied proves `Q` is satisfied. Reflexive impl plus hand-written impls.
pub trait Implies<Q> {}
// (A, B): Implies<A> + Implies<B>, …

/// Proof that principal `P` satisfies `R` within `S`, issued by authority `B`.
pub struct Grant<R, P, S, B> { principal: P, scope: S, _r: PhantomData<fn() -> (R, B)> }

impl<R, P, S, B> Grant<R, P, S, B> {
    pub fn principal(&self) -> &P;
    pub fn scope(&self) -> &S;
    /// A weaker view, e.g. `Grant<(DevicesRead, AuditRead)>` → `Grant<DevicesRead>`.
    pub fn weaken<Q>(&self) -> Grant<Q, P, S, B> where R: Implies<Q>, P: Clone, S: Clone;
    /// Narrow to one resource. The resource must belong to the grant's scope.
    pub fn bind<T: Within<S>>(self, resource: T) -> Result<Grant<R, P, On<T, S>, B>, Mismatch>;
}

/// The only way to construct a `Grant<_, _, _, B>`.
pub struct Minter<B>(PhantomData<B>);
impl<B: Brand> Minter<B> { pub fn new(brand: B) -> Self; pub fn mint<R, P, S>(&self, principal: P, scope: S) -> Grant<R, P, S, B>; }
pub trait Brand: 'static {}
```

A brand is a type with a private field, so only the crate that defines it can construct it. That is what restricts minting, with no macros and no `doc(hidden)` constructors.

### Mattrax bindings: `crates/authz`

- **Brand and alias:** `MattraxAuthority(())` is the brand. `pub type Grant<R, S = Tenant, P = Identity> = grant::Grant<R, P, S, MattraxAuthority>`.
- **Capabilities:** the existing permission markers (`SecretsRead`, `DevicesManage`, `AuditRead`, …) move here as `Capability` impls. So do `Admin` and `Enroll`, and the `Implies` impls: `DevicesManage: Implies<Enroll>`, `DevicesSelfEnroll: Implies<Enroll>`.
- **Principals:**
  - `Identity`: actor, credential, session hint, request origin.
  - `Device`: device ID, platform, request origin.
  - `System`: the task name.
- **Scopes:** `Tenant` (`TenantId`) and `DeletedTenant`. Restore's proof is a different type, so it can't be used on live tenants.
- **`Authority`** is the only holder of the `Minter`. It owns all the checking logic, which moves out of `TenantLayer`:
  - `Authority::tenant::<R>(caller, &context) -> Result<Grant<R>, Denied>`: evaluates `tenant.access`, checks `R`, and records `auth.access_denied` on failure (fail closed).
  - `Authority::device(authenticated device) -> Grant<DeviceProtocol, On<Device>, Device>`: called after MDM, SCEP or envelope authentication.
  - `Authority::system::<T>(&LeaseGuard) -> Grant<T, Tenant, System>`: minted only while a depot lease is held. Tasks that cover all tenants get `Grant<T, Server, System>`.
  - `Authority::upgrade::<Q>(&Grant<R>) -> Result<Grant<Q>, Denied>`: a runtime refinement, e.g. approving with `force`. A denial is audited.
- **Resource binding:** `Within<Tenant>` is implemented for `Device`, `DeploymentRecord` and `SecretInfo` by comparing their tenant. `depot.device_get(&grant, id)` already filters by the grant's tenant. Depot operations on a bound resource still filter by the grant's tenant, so a forged resource value can't cross tenants.
- **Audit coupling:** every principal implements `AuditSource` (`fn audit_actor(&self) -> AuditActor`, `fn origin(&self) -> Option<&RequestOrigin>`). Depot writes build their audit event from the grant through pure constructors in `mttx_domain::audit`, so callers can't omit the event or forge the actor.
- **Testing minter:** behind the `testing` feature, for tests and `crates/sim`. A CI check fails if the release `mattrax` binary's dependency graph enables it.

### Route and handler level

- **Routes provide grants.** `InTenant<R>` provides `(Grant<R>,)` instead of `TenantCaller`. The route type shows the requirement, and the handler's `req.provided.get::<Grant<R>>()` can only be that type.
- **Composite requirements:** for example `InTenant<(DevicesRead, AuditRead)>`. The `api_client!` registration list is updated for each marker used.
- **`Restore<P>`** becomes `InDeletedTenant<P>`, which provides `Grant<P, DeletedTenant>`.
- **`TenantCaller` is removed.** The session-only `Caller` (no tenant) stays for `/api/auth/*` and tenant creation.

### Depot level

- **Every tenant-scoped method takes a grant instead of `&TenantId` and `&Actor`.** For example:
  - `secret_create(&Grant<SecretsWrite>, name, envelope)`
  - `secret_list(&Grant<SecretsRead>, …)`
  - `device_action_create(&Grant<DevicesManage, On<Device>>, …)`
  - `apple_checkin(&Grant<DeviceProtocol, On<Device>, Device>, …)`
  - `purge_tenant(&Grant<Purge, Tenant, System>)`
- **`depot` depends on `authz` and not the other way round.** `authz` gets tenant context through a small trait that `api-backend` implements.
- **Unchanged:** tenant-independent methods (ephemeral values, leases, server key).

#### Conventions for depot areas

Each area follows these rules, so the conversions read the same.

- **Method shapes.** Tenant-scoped methods take the grant the operation needs, never `&TenantId` or `&Actor`. Reads take `&Grant<XRead>`, writes take `&Grant<XWrite>` or the named capability (`secret_delete(&Grant<SecretsWrite>, name)`). The tenant is `grant.tenant()`. The audit actor is `grant.actor()`, which works for every principal. Identity grants also expose `grant.principal().actor()` for the sign-in's `Actor`, which is what the depot stores as a person.
- **Grant types.** Require the narrowest permission the operation needs. Device-protocol methods take `Grant<DeviceProtocol, On<Device, Tenant>, Device>`, and system tasks take `Grant<Task, Tenant, System>` or `Grant<Task, Server, System>`.
- **Resources.** A depot type that carries its tenant implements `Within<Tenant>` by comparing that field with the scope, as `Device` does. A type without a tenant field gets a loader that loads within `grant.tenant()` and binds the result. The area that first binds it adds the loader.
- **Internal methods keep `&TenantId`** only where no grant exists on the path, such as a configuration read while delivering to a device. Name each one in its area's PR.
- **Writes record in the transaction.** Each mutation calls `self.record(&mut tx, grant, Outcome::Success, AuditData::…)` after its change succeeds and before `tx.commit()`. A change that touches no rows returns before recording, so it records nothing. A failure returns before commit, so the event rolls back with the change.
- **Read-only events fail closed.** A read or check-in that changes nothing appends `self.audit_append(&self.audit(grant, Outcome::Success, AuditData::…)).await?` before the response is sent. If the append fails, the request fails.
- **Tests.** Conformance tests build grants with `grant_as::<R>(&tenant, &actor)`. That helper wraps `mttx_authz::testing::mint`, and the depot's dev-dependencies enable the `testing` feature. After each mutation, list the tenant's events with `audit_list(&tenant, &AuditFilter::All, None, 500)`, filter them to the area's kinds, and assert kind, tenant, `AuditActor::identity(&actor, Credential::Cookie, None)` and outcome. Also assert that a call that changes nothing adds no event.

### Tests

- **Compile-fail tests** (`trybuild`, dev-only) for these mistakes:
  - a read grant passed to a write operation
  - minting outside `authz`
  - a `DeletedTenant` grant used on a live tenant
  - a device principal on an admin operation
  - an unbound grant passed where `On<Device>` is required
- **Property (`tear-pbt`):** for every declared `Implies<Q> for R` and every generated permission set, `R::check(set).is_ok()` implies `Q::check(set).is_ok()`. Every impl is listed once in a table the test iterates.
- **Property:** `Authority::tenant` agrees with `CompiledAccess::permissions` plus `R::check` for generated access rules and callers.
- **Sim:** every `auth.access_denied` event matches a request whose caller lacked the permission, and every successful mutation's audit actor is the request's caller.

### AGENTS.md

- Replace the Style section's references to proofs that don't exist with `Grant<R, S, P>`, `Authority`, `On<T>` and the brand rule.
- Add the "Grant" concept next to "Audit event".

### Revised execution order

1. **Foundation:** audit domain types, filter, permission, retention. Already done or in progress.
2. **Authz core:** `crates/grant` (generic) and `crates/authz` (bindings, `Authority`, principals, scopes), with compile-fail and property tests.
2b. **Handoffs and API document order** (see "Handoffs and API document order").
3. **Depot migration plus audit storage, in parallel by area:** secrets, deployments and tenants, devices and actions, Apple, Android and Windows, purge and system. Each area switches to grants and writes its audit events in the same transaction. The `audit_events` migration, queries and retention land first, as a short serial step.
4. **Handler migration plus request origin, in parallel by area:** layers provide grants, handlers use them, origin resolution goes in, and auth events are recorded.
5. **API and SSE, CLI, web UI, sim properties, docs and `AGENTS.md`.**
6. **Final check:** PR closing #1117, plus the pub/sub follow-up issue.
## Handoffs and API document order

Planned during the audit log work and delivered in the same PR, as phase 2b: after `crates/authz`, before the depot migration.

### Why

- **"Approval" means two things.** Today it's both activating a deployment (`approveDeployment`, `mttx deployment approve`, `deployments:approve`) and confirming a code-based sign-in from `mttx` or an Android device (`getApproval`/`postApproval` at `/internal/auth/approvals/:approval`). The docs mix both meanings.
- **The API document is out of order.** Its sidebar follows the order routes happen to be registered, so `Internal` lands in the middle, and a `System` group exists just for the health check.

### Decisions

| Question | Decision |
| --- | --- |
| Name | **Handoff**: `mttx` or an Android device hands its sign-in off to the person's browser, which confirms it with the code the device shows. "Approval" now only ever means deployment approval. |
| Structure | `GET /internal/handoffs/:handoff`, `POST /internal/handoffs/:handoff/confirm` (body: `user_code`, `ownership`), `POST /internal/handoffs/:handoff/deny` (body: `user_code`). No `decision` enum. |
| Rename depth | End to end. Compatibility redirects aren't needed, because the device-authorization response provides the URL. |
| Concept | Add "Handoff" to the `AGENTS.md` Concepts. |
| Sidebar | Tenants, Deployments, Secrets, Domains, Devices, Apple, Auth, OAuth, Protocol, then `GET /health` (untagged; the `System` group is removed), then `Internal` last. `Blobs` merges into `Internal`. |

### Rename map

- **API types and operations:**
  - `ApprovalContext` becomes `HandoffContext`.
  - `ApprovalSubject` becomes `HandoffSubject`.
  - `ApprovalTenant` becomes `HandoffTenant`.
  - `ApprovalPath { approval }` becomes `HandoffPath { handoff }`.
  - `ApprovalDecision`, `ApprovalChoice` and `ApprovalState` are replaced by `ConfirmHandoffRequest { user_code, ownership }` and `DenyHandoffRequest { user_code }`. The responses are `HandoffOutcome` (`confirmed` | `denied`) or no content, whichever reads better in the generated client.
  - Operations are `getHandoff`, `confirmHandoff` and `denyHandoff`, with matching error enums in `crates/api/src/errors.rs`.
- **Server:** `approvals.rs` becomes `handoffs.rs` and `approval_machine.rs` becomes `handoff_machine.rs`, with machine and state names to match. The stored kind `approval/2` becomes `handoff/1`; in-flight requests are dropped, and they expire within 15 minutes anyway. The cookie `__Host-mattrax_approval` becomes `__Host-mattrax_handoff`.
- **Web:** the route `/approvals/:id` becomes `/handoff/:id`, `routes/approval.tsx` becomes `routes/handoff.tsx`, plus the UI copy and the analytics event names and their tests.
- **`mttx`:** the prompt becomes "Open this URL in your browser and confirm the sign-in". Anything else that says "approve" about sign-in changes too.
- **Sim and tests:** actor, action and property names, and the recorded regressions if they name approvals (re-record them if the trace format depends on names).
- **Docs:** reword `docs/management/android.md`, the guide's sign-in text and the OpenAPI descriptions. Check every `approv*` in `docs/` for which meaning it has.

### OpenAPI order

- **One transform sets the tag order.** It replaces `collapse_phase_twins` or sits beside it in `crates/api/src/openapi.rs`, and sets the order of the document's `tags` from one constant list. `/health` has no tag. An Internal-last test pins the order.
- **`GET /health` moves out of the `System` group** and is registered without a group, keeping its summary and description. The `System` group is deleted.
- **`Blobs` merges into the `Internal` group.**
- **Check the result** in the Scalar UI (`/api/docs`): `Internal` at the bottom, `/health` just above it. Then regenerate `packages/api/openapi.json`.
## 1. Event model (`crates/domain/src/audit/`)

Pure core. Every type derives specta `Type`, so it reaches `@mattrax/api` (web) and `crates/client` (`mttx`) unchanged.

```rust
pub struct AuditEvent {
    pub id: AuditEventId,            // ULID, "aud_" prefix
    pub tenant: TenantId,
    pub at: Timestamp,
    pub actor: AuditActor,
    pub origin: Option<RequestOrigin>,
    pub outcome: Outcome,            // Success | Failure { code, message } | Denied { reason }
    pub summary: String,             // one line, derived by the core
    #[serde(flatten)]
    pub data: AuditData,             // #[serde(tag = "kind", content = "data")]
}

pub enum AuditActor {
    Identity { provider, subject, email, credential: Credential, session: Option<SessionHint> },
    Device { device: DeviceId, platform: DevicePlatform },
    System { task: SystemTask },
}

pub enum Credential { Cookie, Dpop, Bearer, MattraxToken }

pub struct RequestOrigin {
    pub ip: IpAddr,
    pub user_agent: Option<String>,
    pub location: Option<Location>,  // country, region, city
}
```

`SessionHint` is a short, non-reversible prefix of the session hash. It can correlate events without revealing the session.

`AuditData` has one variant per kind, with dotted names:

- `deployment.created`, `deployment.committed`, `deployment.approved`, `deployment.approval_rejected`, `deployment.config_read`
- `secret.version_created`, `secret.deleted`, `secret.read`
- `tenant.created`, `tenant.deleted`, `tenant.restored`, `tenant.allowance_changed`
- `device.enrolled`, `device.unenrolled`, `device.deleted`, `device.checkin`, `device.command_delivered`, `device.command_result`, `device.declaration_status`, `device.sync`
- `device_action.created`, `device_action.cancelled`
- `apns.*`, `domain.*`, `file.downloaded`
- `auth.signed_in`, `auth.sign_in_failed`, `auth.session_used`, `auth.session_revoked`, `auth.access_denied`

Device payloads are structured per platform:

- Apple: message type, command UUID and request type, status, `ErrorChain`, declaration status deltas.
- Windows: per-CSP status codes.
- Android: sync errors.
- All platforms: the facts that changed.

`AuditKind` is the payload-free enum, with its string form and family. The filter uses it to check kinds. The pure `summary(&AuditData, &AuditActor) -> String` builds the summary.

## 2. Filter syntax (`crates/domain/src/audit/query.rs`)

```
kind:device.* outcome:failure device:01J… actor.email:*@acme.com ip:10.0.0.0/8 country:AU after:-24h -kind:device.sync (a OR b) "free text"
```

- **Parsing:** `parse(&str, now) -> Result<AuditFilter, QueryError>`. Errors carry the position and suggestions; an unknown key returns `400` with "did you mean".
- **Keys:** `kind` (prefix with `*`), `outcome`, `actor`, `actor.provider`, `actor.subject`, `actor.email` (`*` wildcard), `actor.kind`, `credential`, `device`, `platform`, `deployment`, `command`, `secret`, `ip` (address or CIDR), `country`, `after` and `before` (RFC 3339 or relative such as `-24h`), and free text over the summary.
- **Operators:** implicit AND, `OR`, `-` for negation, parentheses.
- **Public AST:** the UI and CLI can build filters as well as parse them. `Display` prints the canonical query string.
- **Reference evaluator:** `AuditFilter::matches(&AuditEvent)`, used as the test oracle for the SQL compiler.

## 3. Depot (`crates/depot`)

- **Migration `0003_audit`** (SQLite and MySQL) creates `audit_events`:
  - Columns: `tenant_id`, `id`, `at`, `kind`, `outcome`, `actor_kind`, `actor_provider`, `actor_subject`, `actor_email`, `credential`, `device_id`, `deployment_id`, `command_id`, `secret_name`, `ip` (16-byte normalised, so CIDR becomes a range), `country`, `summary`, `data` (JSON of the whole event).
  - Indexes: `(tenant_id, at, id)`, `(tenant_id, device_id, at)`, `(tenant_id, kind, at)`, `(tenant_id, actor_subject, at)`.
- **Writes:** every mutating depot method takes a required `Audit` value and inserts it in the same transaction, so the compiler won't let anyone forget it. Reads and check-ins that change nothing call `audit_append` before the response is sent; if it fails, the request fails.
- **Queries:** `audit_list(tenant, &AuditFilter, cursor, limit)` compiles the AST to parameterised SQL and pages by `(at desc, id desc)`. `audit_get(tenant, id)` returns one event. `audit_since(tenant, &AuditFilter, from)` serves SSE.
- **Retention:** `ActivationPlan` copies `tenant.audit.retention` onto the tenant row at activation. The purge task deletes expired events under a depot lease. Tenant purge deletes the tenant's events.
- **`auth.session_used`:** deduplicated by a unique `(tenant, session hash)` marker, so it's recorded once per session per tenant.

## 4. Request origin

- **Env vars:**
  - `MATTRAX_TRUSTED_PROXIES` (CIDRs).
  - `MATTRAX_CLIENT_LOCATION_HEADERS` (e.g. `country=CF-IPCountry,region=CloudFront-Viewer-Country-Region,city=CloudFront-Viewer-City`).
- **Pure resolver:** `client_origin(peer, &headers, &trusted) -> RequestOrigin`. It walks `X-Forwarded-For` or `Forwarded` right to left, through trusted hops only. Location headers are only read when the peer is trusted.
- **Peer address:** `ruse-hyper` needs a change to put the peer `SocketAddr` in request extensions. This is an upstream PR to `specta-rs/ruse`, used through a git `[patch.crates-io]` until it's released.

## 5. Permission and config

- **Permission:** `audit:read`, included in `administrator` and grantable to custom roles.
- **Config:** `tenant.audit.retention`, parsed and validated in `config-schema` and included in the JSON schema.

## 6. API (`crates/api` and `crates/api-backend/src/handlers_audit.rs`)

- **`GET /api/tenants/:tenant/audit?q=&cursor=&limit=`** returns `AuditPage { items, next_cursor }`.
- **`GET /api/tenants/:tenant/audit/:event`** returns one `AuditEvent`.
- **`GET /api/tenants/:tenant/audit/stream?q=`** is `Sse<AuditEvent, Problem>`:
  - It polls about every second and re-reads a 10s overlap. Deduplication is per connection only.
  - It supports resuming with `Last-Event-ID` and sends heartbeats.
  - It re-checks access on each poll and ends the stream when access is lost.
  - An invalid `q` returns `400` before the stream starts.

## 7. Instrumentation

- **Administrator changes:** deployments (create, commit, approve, rollback, rejected approval), secrets, tenant delete and restore, device actions (create and cancel), device delete, APNs, domains.
- **Device protocol:**
  - Apple (`apple_device/`): authenticate, token update, check-out, Idle and command results, declarative status, enrollment.
  - Windows (`windows_deploy`, `windows_discovery`): enrollment and sync.
  - Android (`management/`): enrollment, sync, unenroll, events.
- **Auth:**
  - Sign-in and sign-in failure through tenant providers.
  - `session_used` for Mattrax SSO and token callers.
  - Session revocation.
  - `access_denied` from `TenantLayer`, only for authenticated callers, so unauthenticated requests can't spam the log.
- **Sensitive reads:** secret reads, deployment config and download URLs, file downloads.
- **Server-level events:** tenant creation (genesis) and allowance changes, attached to their tenant.
- **Background work:** events from purge, sweep and allowance refresh have a `System` actor.

## 8. CLI (`crates/client` and `apps/mttx/src/commands/audit.rs`)

- `mttx audit list [-q <query>] [--limit N] [--json]`
- `mttx audit get <id> [--json]`
- `mttx audit tail [-q <query>] [--json]`, which uses SSE and resumes with `Last-Event-ID` after a disconnect.

The default output is a human-readable table. `--json` prints NDJSON for agents and CI.

## 9. Web UI (`apps/mattrax/web`)

An audit page in the tenant:

- a query box synced to the URL
- a virtualised table
- a detail drawer with a typed renderer per event family
- a "Live" toggle that uses `EventSource` on the stream endpoint
- links from the device and deployment views (pre-filled `device:` and `deployment:` queries)

## 10. Tests

- **`tear-pbt` properties:**
  - Parsing what `Display` prints gives back the same AST.
  - The parser never panics.
  - `client_origin` never trusts headers from an untrusted peer.
  - Retention parsing is correct.
- **Depot conformance (SQLite and MySQL):** compiled SQL returns exactly the events `AuditFilter::matches` accepts, over generated events and filters. Cursor pages neither overlap nor skip.
- **`crates/sim` properties:**
  - Every committed change (activation, secret version, device action, enrollment, deletion) has exactly one matching event with the right actor.
  - Events never cross tenants.
  - After purge, no event is older than retention.
  - A tail client sees every matching event committed within the overlap window.

## 11. Execution

Implemented by Haiku subagents on branch `oscar/o/audit-log`. Follow the revised execution order under "Authorization in the type system". Review and checks (`cargo test`, clippy, bounded sim, web tests) run between phases.

## Queued follow-up PRs

These start after the audit log PR is open, and are stacked on it. Don't start them earlier.

### A. Performance (draft PR on top of `oscar/o/audit-log`)

- **Goal:** about 40% faster and about 40% less memory, across the server (`apps/mattrax` and its crates), `mttx`, and the editor app (`apps/editor`, outside the workspace). JSON parsing and schema and config validation matter most.
- **Method:**
  - Write temporary `criterion` benchmarks and allocation counts (e.g. `dhat` or a counting allocator) for each crate's hot paths. Measure before and after, and put the numbers in the PR. Delete the benchmarks before the PR leaves draft.
- **Candidates:**
  - `mimalloc` vs `jemalloc` as the global allocator in each binary; pick by measurement.
  - `SmallVec`/`SmallString`/`CompactString` on hot paths with short collections.
  - `Arc<str>`/`Arc<[T]>` instead of cloned `String`/`Vec` for shared, immutable data such as compiled config, definitions and access rules.
  - Less JSON round-tripping: borrow while deserialising, use `serde_json::value::RawValue`, and avoid parsing into `Value` and then converting again.
  - Less allocation in schema validation.
  - Anything else profiling finds.
- **Rules:**
  - Behaviour is unchanged and every test passes.
  - No `unsafe` without approval.
  - New dependencies are named in the PR description.
  - Report each crate's real numbers, including any that miss the target.

### B. deslop-please (PR on top of A)

- **Check:** run [`deslop-please`](https://github.com/deterministic-machines/deslop-please) over the Rust and TypeScript code.
- **Fix findings from first principles,** not by moving code around mechanically:
  - `module-cycle` and `tangle`: decide which layer each module belongs in.
  - `field-leak` and `shallow-module`: understand why each field or function exists and how it's used, then hide it behind a narrow interface. Fix the leaks together, not one at a time.
  - `time-in-test`: wait for the thing the test is actually waiting for, or pass the clock in and let the test set it.
- **Diagrams:** draw the structure before and the proposed structure after, in the PR description.
- **Keep it passing:**
  - Add the `deslop-please` rules to `AGENTS.md`.
  - Add a CI step that runs `deslop-please` and fails on findings.
  - Any temporary allow file must be justified per entry and shrink over time. The goal is no allow file.