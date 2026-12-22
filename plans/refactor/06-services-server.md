# 06. Server ↔ Cloud Services

**Depends on:**

- 01, for synchronous calls and the heartbeat lease;
- 04, for creating linked tenants, which this part adds to `POST /tenants`.

It runs in parallel with part 07, against the contract below.

**This part owns:**

- linked creation (every `POST /tenants` when Cloud Services is on);
- unlinking when a deleted tenant is purged;
- the link and billing fields in `GET /tenants/:tenant`.

## Modes

| Mode | Set by | Behaviour |
|---|---|---|
| `off` | `MATTRAX_SERVICES_URL=off` | No calls to Cloud Services. A `MATTRAX_SSO_*` server provider is required. No APNs vendor signing. |
| `self-hosted` | The default. `MATTRAX_SERVICES_URL` unset means `https://mattrax.app`. | Mattrax SSO is the default server provider. Tenants can be linked, and each link needs the organisation's subscription. |
| `cloud` | `MATTRAX_CLOUD_PLATFORM_KEY` set | As `self-hosted`, plus:<br>• Mattrax SSO is always the server provider, with no login claim.<br>• Tenants are always created linked, and can't be unlinked except by deleting them.<br>• Completions carry a platform attestation, so links are hosted: metered, with no Checkout.<br>• The key ID is derived from the platform public key, as link key IDs already are (`services-sdk/src/signing.rs:362`). `MATTRAX_CLOUD_PLATFORM_KEY_ID` is removed. |

`GET /api/v1/health` reports the mode as `services`.

## The link flow

One flow creates a linked tenant or links an existing one. **The server keeps no state until the callback.**

### 1. Start

The server:

- Generates an ML-DSA-65 seed (32 bytes) and derives the public key.
- Builds `state = AEAD(server secret, {seed, purpose: create|link, tenant_id, name, requester: Actor {provider, subject, email}, return_to, exp: 30 min})`.
  - For `create`, `tenant_id` is the client-supplied ID from `POST /tenants` (part 04).
  - `return_to` must be a path on the same origin.
- Returns:
  ```
  approve_url = {services}/services/link?origin=&tenant_id=&name=&key_sha256=&requested_by=&state=
  ```
  - Cloud Services decides whether a link is hosted from the origin: an origin bound to a platform key in `PLATFORM_KEYS` is hosted, and a self-hosted link can't claim one. There's no `hosted` parameter to tamper with.
  - The URL carries a hash of the public key, not the key itself, so it stays short enough to survive a round trip through Stripe Checkout.

### 2. Approve on mattrax.app

The person:

- signs in;
- picks an organisation where they are owner or admin;
- sees the server origin, tenant name and who requested it, and for a self-hosted link the price it adds (part 07).

For a self-hosted link whose organisation has no subscription, Stripe Checkout runs first. mattrax.app stores a draft approval while it does. Part 07 describes this step in detail.

### 3. Callback: `GET /services/link/callback?code=&state=`

This is a browser route and needs no session. The server:

1. Decrypts `state` and derives the key again.
2. For `purpose: create`, if a tenant with `tenant_id` already exists, redirects as success when its genesis actor is `requester`, and refuses otherwise, before calling Cloud Services (part 14). Then calls `POST complete {code, public_key, origin, tenant_id, attestation?}`, signed with that key. Cloud Services treats creating and linking the same; `purpose` stays inside `state`.
   - In cloud mode, `attestation` is a platform-key signature over every other field.
   - `complete` is idempotent for the same key and code until the code expires.
3. In cloud mode, refuses a result with `hosted: false`. **Whenever the server refuses a result** (that, or a link or tenant that already exists under another `link_id`), it immediately calls `DELETE tenant-links/me` signed with the new key, so no orphaned link is left billing.
4. Applies the result:
   - **Approver check.** When the server provider is Mattrax SSO (always on Cloud), a result whose `approver.user_id` isn't the requester's subject is refused, so only the person who started the flow can approve it. With another server provider the two accounts aren't comparable, so any approver is accepted ("Whoever approves pays").
   - **`create`:** creates the tenant with its genesis (part 04), with `requester` as the actor, and the link row. The organisation grants in genesis are added only when the approver check above passed. Otherwise genesis grants only the requester, so someone else who got hold of `approve_url` gains nothing.
   - **`link`:** inserts the link row, replacing a `revoked` row if there is one.
   - **Retries:** if the tenant or link row already exists with the returned `link_id`, the result counts as applied. This covers a browser refresh or back button.
5. Redirects to `return_to`.

**Why it's secure**

- **Completing needs two things:** a signature from the key inside `state`, which only this server can decrypt, and the code from the redirect.
- **Cloud Services still doesn't verify a self-hosted origin.** Anyone can create a link that *claims* any origin under their own organisation. So Cloud Services treats a self-hosted link's origin and tenant ID as unverified labels:
  - Links are keyed by `link_id`.
  - There's no uniqueness on `(origin, tenant_id)`.
  - Nothing is ever shown to other users based on a claimed origin (part 07).
  - A false claim only affects the attacker's own organisation. Their organisation ID appears in the Mattrax SSO claim of their own members on that server, and no tenant there grants it anything.
- **Whoever approves pays.** A leaked `approve_url` lets someone else attach their own organisation, and nothing more. They pay for the link and gain no access (step 4). This applies only to self-hosted servers with their own server provider. `GET /tenants/:tenant` shows the linked organisation, so a wrong one is visible and can be unlinked. On Mattrax SSO servers, including Cloud, the approver check refuses it.
- **Hosted links are verified** by the platform attestation, which is required exactly when the origin is a platform origin.
- **Servers on internal networks work,** because the browser carries the code.

### Server routes

| Route | Requirement | Behaviour |
|---|---|---|
| `POST /api/v1/tenants` (Cloud Services on) | `TenantCreator` | `purpose: create` |
| `POST /api/v1/tenants/:tenant/services/link {return_to?}` | `tenants:write` | `purpose: link`. `return_to` defaults to `/t/:tenant`. Refused when the link is active. Allowed when there's no link or it's `revoked`. Returns `{approve_url, expires_at}`, where `expires_at` is the `state` expiry. |
| `GET /services/link/callback` | `Public` | Completes the flow. |
| `DELETE /api/v1/tenants/:tenant/services` | `tenants:write` | Unlinks. Refused in cloud mode (`409 cloud-tenant-always-linked`). A Cloud Services failure is returned to the caller. On success, or if Cloud Services says the link is already revoked, the row is deleted. |

**Deleting a linked tenant** (`DELETE /tenants/:tenant`) only soft-deletes it. The link stays and keeps heartbeating, so it keeps counting until purge: a self-hosted link toward the $10 quantity, a hosted link through `active_devices`, which falls to zero within 30 days as devices stop checking in. The heartbeat carries no `deleted` flag, so a delete-and-restore around the billing date gains nothing. Restoring brings everything back, on Cloud too.

**Purging a tenant** first calls `DELETE tenant-links/me`. If that fails, the tenant isn't purged this run, and the next purge run tries again. This is the purge's own precondition, not a queue. A link already marked `revoked` is skipped.

**Moving a tenant to another server** with its database needs nothing, because the link key moves with it. If `MATTRAX_PUBLIC_URL` changes, the next heartbeat sends the new `origin`. Cloud Services updates `server_origin` on self-hosted links, so the organisation claim follows the move. Hosted links stay pinned to their platform origin. Without the database, a self-hosted link is revoked on the mattrax.app dashboard, then linked again. Organisation access keeps working throughout, because the claim also counts revoked links.

**How callers follow the flow:**

- **CLI:** opens `approve_url`, then polls `GET /tenants/:tenant` until the link is active or the tenant exists.
- **Web UI:** navigates to `approve_url` with `return_to` set to the tenant page.

**Removed:**

- the typed user code, and `StartTenantLinkRequest { rekey_of, code }`;
- re-keying: `next_private_key`, the `--code` re-key and the Services re-key endpoints;
- `poll_pending_links`/`PendingPoll` (`services.rs:300-439`) and the 5-second loop in `services::run`.

## `tenant_service_links`

```sql
CREATE TABLE tenant_service_links (
  tenant_id             TEXT PRIMARY KEY REFERENCES tenants(id),
  link_id               TEXT NOT NULL UNIQUE,
  status                TEXT NOT NULL CHECK (status IN ('active','revoked')),
  encrypted_private_key BLOB NOT NULL,
  billing_status        TEXT NULL,
  billing_url           TEXT NULL,
  last_heartbeat_at     TEXT NULL,
  last_error            TEXT NULL   -- JSON {code, message, at}
);
```

- **Dropped:** `next_private_key`, `last_success_at`, the three `last_error_*` columns, `apns_expiry_notice`, and the `pending` and `replaced` states.
- **`revoked`** is set when Cloud Services answers that the link is revoked, for example after it was revoked on the dashboard.
- **One helper** does the bookkeeping for revoked, billing and error results: `apply_signed_result(link, result)`.
  - The heartbeat, APNs signing, unlink and the callback all use it.
  - It replaces the four copies in `services.rs`.

## Heartbeat

- **When:** hourly, under the non-releasing lease `services/heartbeat` for 3600 seconds (part 01 §5).
- **What:** each active link makes one signed call with `{origin, version, active_devices, apns_expires_at, warnings[]}`.
  - `active_devices` counts devices that checked in during the last 30 days.
  - The response is `{billing_status, billing_url?}`. Both are stored on the link row, and drive the billing warning and its link. `billing_url` is present when the status is `none` or `lapsed`.
- **It always succeeds for an active link.**
- **What it replaces:**
  - Cloud usage reporting (`cloud.rs:436`, including the period close-out logic);
  - the device-limit email (`cloud.rs:548`);
  - APNs expiry emails (`services.rs:879-915`);
  - the per-call `setServerVersion` write;
  - the `Mattrax-Billing-Status` header, which the server stops parsing (`services-sdk/src/signing.rs:621`, `set_billing_status` at `services.rs:191`).
- **`cloud::device_limit_warning`** becomes a warning derived from `billing_status`, shown in `GET /tenants/:tenant`.

## APNs signing is synchronous

`POST /api/v1/tenants/:tenant/apple/apns/requests` (`apns:write`):

1. Generates the key and the CSR.
2. Calls `apns/sign`.
3. **Only if signing succeeds**, stores the request row in state `signed`, with the encrypted key and the plist.
4. Returns the plist.

**On failure no row is written.** The response is either:

- `503 services-unavailable`: "Mattrax Cloud Services is having an issue, try again";
- `402 billing-required`, with `billing_url` from Cloud Services.

**Other changes:**

- `apple_apns_requests` has two states: `signed → imported`.
- **Removed:** the `pending`, `signing`, `expired` and `denied` states; `StartAppleApnsResponse { outbox_id, verification_url }`; and the polling and `--no-open` in `mttx apple apns setup` (`apple.rs:78-130`).
- Follow-up #1115 (the APNs certificate as configuration) may remove the table entirely later.

## No outbox, no server email

**Removed:**

- **Outbox:**
  - the `service_outbox` table, `ServiceOutboxKind` and the outbox worker;
  - payload encryption and `enqueue_apns_sign` (`services.rs:159`);
  - `GET /tenants/:tenant/services/outbox/:id`, `POST /tenants/:tenant/services/retry` and `mttx services retry`.
- **Mail:**
  - `mail.rs`, `mail/route.rs`, `mail/templates.rs` and `tests/fixtures/email`;
  - `MATTRAX_SMTP_URL`, `MATTRAX_EMAIL_FROM` and the log mailer;
  - `crates/aws/src/ses.rs` (`crates/aws` itself stays, for S3) and `AWS_REGION` for email;
  - `ApiState.mailer`/`ses`, `configure_ses` and `login_mode()`;
  - `send_login_code_via_services`, `active_link_for_account`, `has_active_link` and `LoginCodeRoute`;
  - the `email` inline policy on the `mattrax-cloud-ec2` IAM role. Remove it by hand and note it in `apps/mattrax/cloud/README.md`.
- **Cloud:**
  - everything in `cloud.rs` except attestation signing: `provision_tenant`, the `cloud-pending:` rows, backoff, `Runtime`, `hosted_links`, the usage reporter, `platform_client`, and `is_hosted`/`is_paid`/`is_subscription`;
  - `POST /tenants/:tenant/services/cloud/checkout` and `/portal`.
- **Warning codes and fields:** `SERVICES_OUTBOX_STUCK`, `SERVICES_UNLINK_FAILED` and `TenantLinkInfo.outbox_pending`.
- **The SDK** (`crates/services-sdk`):
  - `SignedClient::send_email`, `create_link`, `rekey_link`, `get_tenant`, `for_platform`, `create_hosted_*` and `report_hosted_usage` (`signing.rs:353-555`);
  - `ErrorCode::InvalidTemplateParams`, `RequestIdReused` and `RequestInProgress`;
  - the browser and account calls in `generated.rs`, which is regenerated from the Services OpenAPI.

## Contract with Cloud Services

Exact paths are in the Services OpenAPI, under `/services/api/v1`. `crates/services-sdk` is generated from it, and covers only the signed tenant-link calls below. Better Auth's own endpoints (`/services/auth/*`) aren't in that document and have no Rust client: only the Mattrax server talks to Cloud Services, and `mttx` never talks to mattrax.app.

| Call | Auth | Request → response |
|---|---|---|
| `GET /services/link` (Solid page) | Mattrax account session | The query above. The page's approve action is a POST under `/services/api/v1`, which redirects to `{origin}/services/link/callback?code=&state=`. |
| `POST tenant-links/complete` | Signed by the new key: ML-DSA-65, using today's canonical request scheme. The key must hash to `key_sha256`. | `{code, public_key, origin, tenant_id, attestation?}` → `{link_id, organization_id, hosted, approver: {user_id, email}}`. Idempotent for the same key and code. |
| `POST tenant-links/me/heartbeat` | Signed by the link key | `{origin, version, active_devices, apns_expires_at, warnings}` → `{billing_status: free \| active \| none \| lapsed, billing_url?}` |
| `POST tenant-links/me/apns/sign` | Signed by the link key | `{csr}` → `{plist}`. `402 {billing_url}` when the link may not sign. |
| `DELETE tenant-links/me` | Signed by the link key | → `204`. Idempotent: an already revoked link also returns `204`. Hosted links are accepted, because purging a Cloud tenant calls it. |
| Mattrax SSO (OIDC) | n/a | Issuer `https://mattrax.app`, with discovery at `/.well-known/openid-configuration`.<br>• `client_id` is the server's origin, and the redirect is `{origin}/auth/sso/callback`.<br>• Public client with PKCE; refresh tokens with a reuse interval.<br>• Claims: `sub`, `email`, `email_verified`, `name` and `https://mattrax.app/orgs`. |

**The organisation claim** lists `<organization_id>/<role>` (`owner`, `admin` or `member`) for each of the user's organisations that owns a link, active or revoked, whose origin equals the `client_id`.

Revoking a link stops signing and billing. It doesn't take away access that a tenant granted through the claim, so a revoke can't lock a tenant out. Access is changed in `tenant.access`.

- A server never learns about organisations that aren't linked to it.
- Every tenant on a server sees the same claim. Access entries only match their own organisation, so that's accepted.

## Tests

- **Rewrite:**
  - `services.rs` and `cloud.rs`: the link flow, an idempotent completion, the heartbeat, synchronous APNs, unlink at purge, a revoked link skipped, and unlink refused in cloud mode;
  - `services-sdk/tests/platform_signing.rs`: the attestation.
- **Delete:** the outbox, SES, login-code, checkout and portal tests.