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
| Docs | New `docs/management/audit-log.md` (query syntax, event kinds); new env vars in `docs/self-hosting.md`. |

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

Implemented by Haiku subagents on branch `oscar/o/audit-log`, with review and checks (`cargo test`, clippy, bounded sim, web tests) between phases.

1. **Foundation:** domain types, filter parser and its properties, permission, config knob.
2. **In parallel:** depot (migration, write, query, purge, conformance) and request origin (`ruse-hyper` PR, git patch, resolver, env vars).
3. **Instrumentation in parallel, by area:** admin handlers, Apple protocol, Windows and Android, auth, sensitive reads plus server-level events.
4. **In parallel:** API and SSE, CLI, web UI, sim properties, docs and `AGENTS.md` concept.
5. **Final check:** full CI-equivalent run, then a PR that closes #1117, plus the pub/sub follow-up issue.