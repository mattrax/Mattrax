# Cloud Services: server keys, tenants and accounts

Status: implementing on `oscar/o/tenant-creators` (PR #1122)
Date: 2026-12-25
Builds on `plans/tenant-creators/README.md`. Takes the access model from the owner's `plans/services-simplify/` (Cloud asks the server live) and supersedes it everywhere else.

## Goal

Cloud Services knows **Mattrax accounts** and which **server origins** it issued them ID tokens for. **Tenants** exist only as Stripe customers, found by metadata **(server key, tenant ID)**. Cloud Services is a relay: it keeps no billing, server or tenant state of its own. It never stores, caches or evaluates `tenant.access`: whenever it needs to know what an account may see or do on a tenant, it asks the server that hosts it, at that moment, over the server's connection. Organisations, tenant links, platform keys, attestation, claims and published access are gone.

## Decisions (from the owner, 2026-12-25)

| Question | Choice |
|---|---|
| How mattrax.app knows which tenants an account can act on | **Asked live.** Cloud issues every Mattrax SSO ID token (`aud` = the server origin), so it records the route (account, origin) when it issues one (`account_servers`, routing only). The dashboard sends `access {account}` to the one connected key that announced each origin in `hello` and shows the answers. An origin no connected key announced is offline; one announced by more than one key is a conflict, and no key is asked. |
| Transport | Every replica keeps an outbound **WebSocket** to a **Durable Object** per server key. Works behind firewalls and NAT: no inbound route to the server is ever needed. |
| Who may create tenants with a Cloud Services grant | **The server decides.** Cloud issues a grant to any verified account for a known server key. The server accepts it only if `MATTRAX_TENANT_CREATORS` allows that account (`services` = any Mattrax account; `mattrax:email=…`, `mattrax:email_domain=…`, `mattrax:subject=…` = named accounts). |
| Billing permission | Before every billing operation Cloud asks the server live (`access`) and requires `billing:manage` on that tenant. If the server isn't connected, the operation is refused. Billing is hosted-only, and hosted servers are ours. |
| Audit log | None on Cloud Services. |
| Billing record | **Stripe only.** A hosted tenant is a Stripe customer with metadata `server_key` and `tenant_id`, found live with Stripe's customer search. No webhook, no D1 mirror. |
| Free devices | **Per-tenant flags from Cloud Services.** A hosted server reports each tenant's usage; Cloud answers `{enrollment_blocked}`. `FREE_DEVICES` is a Worker setting (default 5), so it changes without a server update. |
| Cloud Services URL | Hardcoded `https://mattrax.app`. Debug builds of the server and `mttx` read `MATTRAX_SERVICES_URL`. Tests inject it through `Settings`/`Context`. |
| `mttx` Mattrax account (device flow, `id-token` bound to a DPoP key) | Kept. |

## Identities

| Identity | Proves itself with | Known on Cloud Services as |
|---|---|---|
| Server | ML-DSA-65 **server key**, generated on first boot, encrypted in the depot (`pki_state` `services/server_key`, insert-if-absent) | Key ID: `SigningKey::fingerprint()` (`sha256:<hex>`) |
| Tenant | Its server | Stripe customer metadata `server_key`, `tenant_id` (hosted tenants only) |
| Mattrax account | Passkey or email code | Better Auth user |

**Hosted** means the server key ID is in Cloud Services' `HOSTED_SERVER_KEYS`. The server learns it from the `hello` reply and only uses it to decide whether to report usage.

## Server settings

- `MATTRAX_SERVICES=on|off` (default `on`). Debug builds only: `MATTRAX_SERVICES_URL`.
- `MATTRAX_TENANT_CREATORS` is **required** (startup error when unset or empty), a comma-separated list of:
  - `secret:<sha256 hex>`: the hash of an operator's setup secret;
  - `services`: Cloud Services grants for any Mattrax account (Mattrax Cloud sets this);
  - `mattrax:email=<email>`, `mattrax:email_domain=<domain>`, `mattrax:subject=<sub>`: Cloud Services grants for those accounts only (ASCII case-insensitive email);
  - `none`: creation off (alone only).
  - Any `services` or `mattrax:` entry needs Cloud Services on.
- The rule is one pure function with a `tear-pbt` property.

## Connection

- Each replica connects to `wss://mattrax.app/services/connect` when Services is on. The upgrade itself is signed: `X-Mattrax-Key` (the ML-DSA-65 public key), `X-Mattrax-Timestamp` (Unix seconds), `X-Mattrax-Nonce` (32 random bytes) and `X-Mattrax-Signature`: pure ML-DSA-65 over `"mattrax services connect\n{audience}\n{timestamp}\n{nonce}"`, where the audience is Cloud Services' origin. The Worker routes the upgrade to the Durable Object of the key's ID; the Durable Object accepts it only when the signature verifies for its own origin, the timestamp is within 5 min of its clock, and the nonce is new (it keeps nonces until their timestamp is stale). Otherwise `401`, and no socket exists. There's no in-band handshake: every frame on an accepted socket is from the key's holder.
- The server's shell (`crates/api-backend/src/services.rs`) is a loop: connect, send `hello`, serve until the socket closes, wait, reconnect. Backoff 1 s → 5 min with jitter, reset only after a `hello` reply. A server is **connected** once Cloud answers `hello`, until the socket closes.
- **Framing:** `{id, type, body}` requests, `{id, ok}` / `{id, error: {code, message}}` responses, both directions, 10 s timeout. Nothing is queued or retried: a call while disconnected fails at once, and one in flight fails when the socket closes.
- **Durable Object** `ServerConnection`, one per key ID, Hibernation API, any number of sockets; each socket's attachment holds its key ID, connecting IP, open time and the origin it announced in `hello`. Cloud also records the origin per key (`server_origins`). Requests go to the socket that opened or pinged most recently; a socket silent for 75 s is closed instead.
- **Keepalive:** the server sends `ping` every 30 s; the Durable Object auto-responds `pong`; a ping unanswered for 45 s loses the connection.
- Cloud requests are handled off the connection loop through `ApiState::spawn`.

### Messages

Rust types in `crates/services-sdk`; JSON fixtures in `crates/services-sdk/fixtures/` are the contract, and both sides round-trip every fixture.

| Direction | Type | Body | Reply |
|---|---|---|---|
| server → Cloud | `hello` | `{origin, version}` | `{hosted}` |
| server → Cloud | `usage` | `{tenant_id, active_devices}` | `{enrollment_blocked}` when hosted, `{}` otherwise |
| server → Cloud | `purged` | `{tenant_id}` | `{}` |
| server → Cloud | `apns_sign` | `{tenant_id, csr}` | `{plist}` |
| Cloud → server | `access` | `{account: {sub, email, email_verified, name}}` | `{tenants: [{tenant_id, name, permissions}]}` |

- **`access`**: the server builds the identity exactly as for a `mattrax` sign-in (verified email only when `email_verified`) and returns every non-deleted tenant whose access grants it anything, with its permission names. Cloud is the issuer of these identities, so the claims are trusted as the IdP's.
- **`purged`** is sent when the server purges a tenant. Cloud cancels the live subscriptions of that tenant's Stripe customers. A lost message costs nothing for a free tenant; a billed one keeps its subscription until someone cancels it in Stripe.
- **`usage`**: a hosted server reports a tenant's active devices after each new device, every hour (one replica, under the depot lease `services/usage`), and before refusing a device. Cloud answers the tenant's **flags**: `enrollment_blocked` is true when the tenant has no live subscription and `active_devices >= FREE_DEVICES`. A self-hosted server gets `{}` and is never blocked; Cloud reads nothing from Stripe for it. The server stores the flags on the tenant (`tenants.services_flags`); unknown flags are ignored, so more can be added. While the stored flags block, the server refuses new devices with `device-limit-reached`, but first reports usage live and takes the fresh flags, so subscribing unblocks at once. If Cloud can't answer, the stored flags stay.

### Why spoofing doesn't matter

- **Routes are made only by Cloud issuing an ID token** to that account for that origin. Nothing a server sends routes an account.
- **A contested origin asks no one.** When more than one connected key announces an origin, the dashboard shows it as a conflict and sends `access` to none of them, so a rogue key announcing a real server's origin learns nothing while that server is connected.
- **Answers are scoped to the key that gave them.** Cloud never acts on what one server says about another.
- **Visibility grants nothing.** Every action is decided by the server.
- **Grants are bound to a server key** (`server_key` claim, checked by the server), so announcing another server's origin gets nothing.
- **No origin confirmation is needed.** It existed only to stop published `email_domain` entries from listing a rogue tenant to a whole domain. With live answers routed by issued ID tokens, that can't happen, and servers behind firewalls work exactly like reachable ones.
- **Accepted risk:** while a server is offline, any key can announce its origin and be the only one. Whenever an account routed to that origin opens the dashboard, that key receives an `access` request carrying the account's `sub`, email and name, and can answer with any tenant names, which the dashboard shows under the real server's origin. It grants nothing on any server, and it ends when the real server reconnects (a conflict) or the route expires.

## Cloud Services data (D1, `0001_init.sql` edited in place)

| Table | Columns |
|---|---|
| `account_servers` | PK `(account_id, origin)`, `issued_at` (the last ID token Cloud issued the account for that origin: the browser OIDC flow and `POST /services/api/id-token`). Routing only. A row is deleted when the origin's server successfully answers `access` for that account with no tenants, and by the daily cron once `issued_at` is more than 90 days old. |
| `server_origins` | PK `server_key`, `origin`, `announced_at` (the key's last `hello`). The dashboard counts a key for an origin only while its connection still reports that origin. The daily cron deletes rows announced more than 90 days ago. |
| Kept | The Better Auth tables, and the vendor certificate and upload-token tables for APNs |
| Deleted | `servers`, `tenant_billing`, `tenants`, `tenant_access`, the claim and origin-confirmation columns, `subscription`, `user.stripeCustomerId`, `audit_events`, organisation tables, `tenant_links`, `link_approvals` |

### Routes

| Route | Purpose |
|---|---|
| `GET /services/connect` | WebSocket upgrade |
| `GET /services/api/me/tenants` | For each of the account's `account_servers` origins in parallel, sends `access` (3 s) to the one connected key that announced it. Returns `[{status: "connected", origin, server_key, hosted, tenants: [{tenant_id, name, permissions}]} \| {status: "offline" \| "conflict", origin}]`; an origin with no announcing key, or whose key doesn't answer, is offline; one announced by more than one key is a conflict. The tenant page reads this list. |
| `POST /services/api/id-token {audience}` | Records the route (account, `audience`) |
| `POST /services/api/tenant-grants {server_key, tenant_id}` | Any verified account; `aud` = the origin the key's connected socket announced; `404` when it isn't connected |
| `GET /services/tenant-grant?server_key&tenant_id&name` | Browser flow, redirects to `<origin>/new#grant=…` |
| `POST /services/api/tenants/:server/:tenant/billing` | Hosted only; live `access` must include `billing:manage` on that tenant; then the portal when the tenant's Stripe customer has a live subscription, otherwise Checkout. `503` when the server isn't connected. |
| Deleted | `/services/api/claim` and its page, `/services/api/stripe/webhook` |

## Billing

- **The tenant is the billing identity**: one Stripe customer per hosted tenant, with metadata `server_key` and `tenant_id`, found live with Stripe's customer search. Opening billing creates the customer when there's none, with an idempotency key from the server key and tenant ID so search lag can't make a duplicate. A subscription is live when its status is `active`, `trialing` or `past_due`. Checkout offers the trial only to a customer that never had a subscription, and collects the billing email and address onto the tenant's customer.
- **`billing:manage`** is a tenant permission granted by roles like any other; the server reports it in `access`.
- **Usage:** each `usage` for a subscribed tenant becomes a Stripe meter event with `max(0, active_devices - FREE_DEVICES)`: the free devices are subtracted before metering, so the price stays a flat per-unit metered price. The meter aggregates with `last`, so reports can repeat.
- Self-hosted tenants aren't billed. Billing them later needs a rule for offline servers, which can't answer `access` or report `usage`.

## APNs

`apns_sign` from any connected server, existing CSR checks, signed with the vendor certificate. Limits per key and per IP. The server records the signing.

## Server

- Delete: publishing (`tenants` snapshots, republish timer, `PublishedEntry`, flattening and its property), `authorize` and the `mattrax-authorize+jwt` type, claim handling and health `unclaimed`.
- Add: the `access` handler (property: its answer equals the evaluator's permissions for that identity on every tenant), `usage` reports and stored flags, `purged` on purge, the creator entries above. A refused Cloud Services grant is `403 creator-not-allowed`.
- Tenant view `services`: `{enrollment_blocked, active_devices}`; the web tenant page links to billing on mattrax.app while blocked.
- Health `services`: `{state: off | connected | disconnected, key_id}`.

## `mttx` and web UI

- `mttx init` / `/new` with a services grant refused by the server (`creator-not-allowed`): explain that the operator adds `mattrax:email=<you>` (or `services`) to `MATTRAX_TENANT_CREATORS`.
- Claim hints and pages are removed.

## Simulator properties

- The dashboard asks about each routed origin exactly the one connected key that announced it, and no key while more than one does.
- For a connected server, an account's dashboard entry equals the server's live `access` answer at that moment; offline servers show no tenants.
- A billing action happens only after a live `access` answer containing `billing:manage` for that tenant.
- A tenant created with a Cloud Services grant was allowed by `MATTRAX_TENANT_CREATORS`.
- A delivered `purged` leaves the tenant with no live subscription.
- A hosted tenant at or past its free devices, without a subscription and blocked by its stored flags, never gains a device.
- A subscribed tenant Cloud has answered `usage` for since subscribing is never blocked by its flags.
- Enrollment is refused for flags exactly when the stored flags block and Cloud, asked over the replica's connection, still blocks or can't be asked.
- The server never changes access because of anything Cloud says.

## AGENTS.md (needs approval)

- Cloud Services bullets: accounts; dashboard asks servers live, routed by Mattrax sign-ins; billing per hosted tenant (tenant is the Stripe customer); APNs for connected servers. Remove the Claim bullet.
- Rule: "Cloud Services never evaluates or caches `tenant.access`; it asks the server live over the server's connection."
- Mattrax Cloud rule: Cloud sets `MATTRAX_TENANT_CREATORS=services`.

## Follow-ups

- Billing self-hosted tenants (offline rule).
- Remote access over the same connection.
- Losing the depot loses the server key; a hosted server must never lose it because its tenants' Stripe customers are found by it (backup requirement in `apps/mattrax/cloud/README.md`).
- Fan-out latency on `/me/tenants` if accounts span many servers.
- Stripe search rate limits if hosted servers grow many tenants: each `usage` costs a customer search and a subscription list.