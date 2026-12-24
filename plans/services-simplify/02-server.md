# 02. Server

Depends on: nothing. Builds against the Cloud Services contract in part 01.

## Server key

- **`services::ServerKey`** derives an ML-DSA-65 seed from `MATTRAX_SECRET_KEY` with the purpose label `mattrax services server key`, using the same KDF as the other derived secrets. It exposes `key_id()` and `sign()`.
- **No depot state.** Every replica derives the same key.
- **`SignedClient::for_server(key)`** replaces `for_link`. `Egress` is used for every call.

## Sync

- **When it runs.**
  - `services::run` runs `sync` hourly under the existing `services/heartbeat` lease, renamed `services/sync`.
  - It also runs immediately (spawned through `ApiState::spawn`, not awaited by the request) after tenant create, tenant delete or restore, and after any activation whose compiled `tenant.name` changed.
- **What it sends.** Every non-purged tenant's ID, name, active device count and APNs expiry.
- **What it stores.**
  - On success: `tenants.enrollment_limit` from the reply, and `services_sync.synced_at`.
  - On failure: `services_sync.last_error`.
  - Failures are only reported, never queued or retried outside the next run (no outbox, as today).
- **Mode.** With `MATTRAX_SERVICES_URL=off` there is no sync, and `enrollment_limit` stays null.

## Handoffs

Handoffs are a sans-IO machine in `crates/machine` (or a reuse of the APNs request machine), because they wait. They have a reviewed `transitions!` table, and a thin shell makes the calls.

- **Start.** `services::handoff(tenant, purpose, payload, requested_by, return_path)`:
  - calls `POST /servers/me/handoffs` with `return_url = {public_url}/services/handoff/callback`;
  - returns `{id, url}`.
- **Callback.** `GET /services/handoff/callback?handoff=` is a browser route with no session, because the handoff ID is the capability:
  1. Calls `complete` and dispatches on purpose.
  2. `apns`: finds the `apple_apns_requests` row by `handoff_id`, verifies the returned plist matches the stored CSR, and stores it. The request moves `awaiting_approval → signed` (import keeps today's rules).
  3. `billing`: nothing to store; it starts a `sync` so the new `enrollment_limit` shows up.
  4. Redirects to the request's return path, which is same-origin only.

The callback is idempotent:
- a second callback sees the request already `signed` and redirects as success;
- an unknown handoff ID shows an error page.

## APNs

- **`start_apns_request`** (`apple_admin.rs`):
  - generates the key and CSR as today;
  - opens an `apns` handoff carrying the CSR;
  - stores the row as `awaiting_approval` with `handoff_id`;
  - returns `{request_id, approve_url}`.
- **Errors.** `NotLinked`, `BillingRequired` and `Revoked` are deleted. A Cloud Services failure is the usual `503 services-unavailable`.
- **Polling.** `GET /tenants/:tenant/apple/apns` reports `awaiting_approval` with `approve_url`, so `mttx` and the web UI can poll.

## Enrollment limit

Enrollment entry points refuse new devices with `enrollment-limit` once `enrollment_limit` is set and the tenant's active device count (same definition as `sync`) has reached it. Re-enrolling a device that's already active is allowed. The rule is a `tear-pbt` property: enrollment is accepted exactly when limit is null, or count < limit, or the device is already active.

## Tenants

- **`create_tenant`** loses `awaiting_link`, the `return_to` field and the restart-link branch. It is genesis plus a spawned `sync`. An ID that already exists keeps today's same-creator idempotency.
- **`create_genesis`** loses the organisation entries and the `ORGANISATION_CLAIM` constant.
- **Purge** no longer unlinks. The next `sync` omits the tenant.
- **`GET /tenants/:tenant`** returns `services` instead of `link`.

## No Cloud mode

- Delete `cloud.rs`, `Settings::cloud_platform_key`, `state.cloud` and every branch on it.
- `MATTRAX_LOGIN_CLAIM` becomes required whenever the server provider is Mattrax SSO, and accepts `*` for "anyone who signs in". Mattrax Cloud sets `*`.
- `MATTRAX_ANALYTICS=on` mounts the PostHog proxy and sets `analytics: true` in the UI document. Mattrax Cloud sets it.
- Health `services` becomes `off` or `on`.

## Depot

- Delete `TenantServiceLink`, `TenantServiceLinkStatus`, `crates/depot/src/services.rs` and the `tenant_service_link_*` methods.
- `tenant_create` drops `link`, and the purge transition drops its link outcome.
- Add `tenant_enrollment_limits_set(&[(TenantId, Option<u32>)])` (one transaction) and `services_sync_get`/`services_sync_set`.
- `apple_apns_requests`: add `handoff_id` and `awaiting_approval`, and `apns_request_by_handoff`.
- Update the conformance tests in `crates/depot/src/conformance.rs` for both SQLite and MySQL.

## Deleted

- **`services.rs`:** `start`, `finish`, `complete`, `unlink`, `apply_signed_result`, sealed link state and attestation.
- **`handlers_services.rs`:** link start, unlink and link callback.
- **`crates/api`:** `TenantLinkInfo`, `TenantLinkStatus`, `TenantBillingStatus`, `TenantLinkError`, `StartTenantLink*`, `ProblemDetails::billing_url` and `CreateTenantResponse::AwaitingApproval`.
- **`services-sdk`:** regenerate it from the new Cloud Services OpenAPI, and delete the platform signing test.