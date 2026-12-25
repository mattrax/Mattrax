# Cloud Services: server keys, tenants and accounts

Status: implementing on `oscar/o/tenant-creators` (PR #1122)
Date: 2026-12-25
Builds on `plans/tenant-creators/README.md`. Takes the access model from the owner's `plans/services-simplify/` (Cloud asks the server live) and supersedes it everywhere else.

## Goal

Cloud Services knows **Mattrax accounts**, **servers** (by server key) and, only for billing, **tenants** keyed by **(server key, tenant ID)**. It never stores, caches or evaluates `tenant.access`: whenever it needs to know what an account may see or do on a tenant, it asks the server that hosts it, at that moment, over the server's connection. Organisations, tenant links, platform keys, attestation, claims and published access are gone.

## Decisions (from the owner, 2026-12-25)

| Question | Choice |
|---|---|
| How mattrax.app knows which tenants an account can act on | **Asked live.** The server forwards Mattrax SSO ID tokens it receives (`signed_in`), so Cloud knows which servers to ask about an account (`account_servers`, routing only). The dashboard sends `access {account}` to each of them and shows the answers. Offline servers are listed by origin as offline, with no tenants. |
| Transport | Every replica keeps an outbound **WebSocket** to a **Durable Object** per server key. Works behind firewalls and NAT: no inbound route to the server is ever needed. |
| Who may create tenants with a Cloud Services grant | **The server decides.** Cloud issues a grant to any verified account for a known server key. The server accepts it only if `MATTRAX_TENANT_CREATORS` allows that account (`services` = any Mattrax account; `mattrax:email=…`, `mattrax:email_domain=…`, `mattrax:subject=…` = named accounts), or the account already has `tenants:write` on a tenant of this server. |
| Billing permission | Before every billing operation Cloud asks the server live (`access`) and requires `billing:manage` on that tenant. If the server isn't connected, the operation is refused. Billing is hosted-only, and hosted servers are ours. |
| Audit log | None on Cloud Services. |
| Cloud Services URL | Hardcoded `https://mattrax.app`. Debug builds of the server and `mttx` read `MATTRAX_SERVICES_URL`. Tests inject it through `Settings`/`Context`. |
| `mttx` Mattrax account (device flow, `id-token`, token exchange) | Kept. |

## Identities

| Identity | Proves itself with | Known on Cloud Services as |
|---|---|---|
| Server | ML-DSA-65 **server key**, generated on first boot, encrypted in the depot (`pki_state` `services/server_key`, insert-if-absent) | Key ID: `SigningKey::fingerprint()` (`sha256:<hex>`) |
| Tenant | Its server | `(server key ID, tenant ID)`, only in `tenant_billing` |
| Mattrax account | Passkey or email code | Better Auth user |

**Hosted** means the server key ID is in Cloud Services' `HOSTED_SERVER_KEYS`. The server never knows whether it is hosted.

## Server settings

- `MATTRAX_SERVICES=on|off` (default `on`). Debug builds only: `MATTRAX_SERVICES_URL`.
- `MATTRAX_TENANT_CREATORS` is **required** (startup error when unset or empty), a comma-separated list of:
  - `p256:<base64url>`: an operator key (key grants);
  - `services`: Cloud Services grants for any Mattrax account (Mattrax Cloud sets this);
  - `mattrax:email=<email>`, `mattrax:email_domain=<domain>`, `mattrax:subject=<sub>`: Cloud Services grants for those accounts only (ASCII case-insensitive email);
  - `none`: creation off (alone only).
  - Any `services` or `mattrax:` entry needs Cloud Services on.
  - Whatever the setting, a Cloud Services grant is also accepted from an account that has `tenants:write` on an existing tenant of this server, when Cloud Services is on.
- The rule is one pure function with a `tear-pbt` property.

## Connection

- Each replica connects to `wss://mattrax.app/services/connect` when Services is on; the upgrade carries `X-Mattrax-Key-Id`, and the Worker routes it to that key's Durable Object.
- Sans-IO machine in `crates/services-sdk`: connecting → authenticating → awaiting hello → open → backing off. Backoff 1 s → 5 min with jitter, reset only after a `hello` reply.
- **Handshake:** `{type: "challenge", nonce}` (32 bytes), then `{type: "auth", public_key, signature}`: pure ML-DSA-65 over `"mattrax services connect\n" || nonce`. A failed `auth` closes with 4001.
- **Framing:** `{id, type, body}` requests, `{id, ok}` / `{id, error: {code, message}}` responses, both directions, 10 s timeout, one retry on the next open socket.
- **Durable Object** `ServerConnection`, one per key ID, Hibernation API, any number of sockets, request frames processed in order per socket; `ok`/`error` replies to Cloud's own requests settle at once, never queued behind a slow request. Requests go to the most recently active socket. `last_seen_at` is updated on frames and by an alarm while a socket is open; a server is **connected** when `last_seen_at` is within 2 minutes.
- **Keepalive:** the server sends `ping` every 30 s; the Durable Object auto-responds `pong`; a ping unanswered for 45 s loses the connection.
- Cloud requests are handled off the connection loop through `ApiState::spawn`.

### Messages

Rust types in `crates/services-sdk`; JSON fixtures in `crates/services-sdk/fixtures/` are the contract, and both sides round-trip every fixture.

| Direction | Type | Body | Reply |
|---|---|---|---|
| server → Cloud | `hello` | `{origin, version}` | `{limits}` |
| server → Cloud | `signed_in` | `{id_token}` | `{}` |
| server → Cloud | `purged` | `{tenant_id}` | `{}` |
| server → Cloud | `apns_sign` | `{tenant_id, csr}` | `{plist}` |
| Cloud → server | `access` | `{account: {sub, email, email_verified, name}}` | `{tenants: [{tenant_id, name, permissions}]}` |
| Cloud → server | `limits` | `{version, limit, exempt: [tenant_id]}` | `{}` |
| Cloud → server | `usage` | `{}` | `{tenants: [{tenant_id, active_devices}]}` |

- **`signed_in`** is sent (spawned, never queued) whenever the server receives a Mattrax SSO ID token: at a `mattrax` sign-in callback, at each claims recheck that returns a new ID token, and at token exchange. Cloud records `account_servers (account = sub, server key, origin)` only when the token carries Cloud's own valid signature, was issued in the last 10 minutes, and its `aud` equals the origin this key announced in `hello`.
- **`access`**: the server builds the identity exactly as for a `mattrax` sign-in (verified email only when `email_verified`) and returns every non-deleted tenant whose access grants it anything, with its permission names. Cloud is the issuer of these identities, so the claims are trusted as the IdP's.
- **`purged`** is sent when the server purges a tenant. Cloud cancels that tenant's subscription. A lost message costs nothing for a free tenant and is caught by the daily cron for a billed one (a subscribed tenant missing from `usage` is logged, never cancelled automatically).
- **`limits`**: on a hosted server a tenant without a live subscription may have 5 active devices: `{version, limit: 5, exempt: [subscribed tenant IDs]}`; self-hosted servers get `{limit: null, exempt: []}`. Returned in the `hello` reply and pushed on every subscription change. The version is also bumped whenever the key joins or leaves `HOSTED_SERVER_KEYS`, so a newly hosted or un-hosted server stores its new limits at its next `hello`. The server keeps the newest by `version` in `pki_state` `services/limits` (compare-and-set) and folds it into `max_devices` (`device-limit-reached`).

### Why spoofing doesn't matter

- **Routing rows need a real Mattrax SSO ID token** Cloud issued to that account for the origin the key announced. A rogue key's tenants only appear for people who signed in to it.
- **Answers are scoped to the key that gave them.** Cloud never acts on what one server says about another.
- **Visibility grants nothing.** Every action is decided by the server.
- **Grants are bound to a server key** (`server_key` claim, checked by the server), so announcing another server's origin gets nothing.
- **No origin confirmation is needed.** It existed only to stop published `email_domain` entries from listing a rogue tenant to a whole domain. With live answers routed by real sign-ins, that can't happen, and servers behind firewalls work exactly like reachable ones.
- **Accepted risk:** someone holding a leaked ID token inside its 10-minute window can replay it through their own key announcing the same origin. That routes the victim's account to the attacker's key: whenever the victim opens the dashboard, the attacker's key receives an `access` request carrying the victim's `sub`, email and name, and can answer with any tenant names, which the dashboard shows under the victim's real server origin. It grants nothing on any server. The row lasts until 90 days after the last `signed_in` the key forwarded that Cloud accepted, and the attacker cannot renew it without another fresh token.

## Cloud Services data (D1, `0001_init.sql` edited in place)

| Table | Columns |
|---|---|
| `servers` | `key_id` PK, `public_key`, `origin`, `version`, `last_seen_at`, `limits_version`, `limits_hosted` (whether the key was in `HOSTED_SERVER_KEYS` when its limits were last computed; a change bumps `limits_version`) |
| `account_servers` | PK `(account_id, server_key)`, `origin`, `signed_in_at` (the last accepted `signed_in`). Routing only. A row is deleted when the server successfully answers `access` for that account with no tenants, and by the daily cron once `signed_in_at` is more than 90 days old. |
| `tenant_billing` | PK `(server_key, tenant_id)`, `stripe_customer_id`, `stripe_subscription_id`, `subscription_status`, `updated_at` |
| Deleted | `tenants`, `tenant_access`, the claim and origin-confirmation columns, `subscription`, `user.stripeCustomerId`, `audit_events`, organisation tables, `tenant_links`, `link_approvals` |

### Routes

| Route | Purpose |
|---|---|
| `GET /services/connect` | WebSocket upgrade |
| `GET /services/api/me/tenants` | Sends `access` to each of the account's `account_servers` in parallel (3 s each). Returns `[{server_key, origin, connected, hosted, tenants: [{tenant_id, name, permissions, subscription}]}]`; offline servers have `tenants: []`. The tenant page reads this list. |
| `POST /services/api/id-token {audience}` | Unchanged |
| `POST /services/api/tenant-grants {server_key, tenant_id}` | Any verified account; `aud` = the key's last announced origin; `404` for an unknown key |
| `GET /services/tenant-grant?server_key&tenant_id&name` | Browser flow, redirects to `<origin>/new#grant=…` |
| `POST /services/api/tenants/:server/:tenant/billing` | Hosted only; live `access` must include `billing:manage` on that tenant; then Checkout or the portal for the tenant's Stripe customer. `503` when the server isn't connected. |
| `POST /services/api/stripe/webhook` | Updates `tenant_billing`, bumps `limits_version`, pushes `limits` |
| Deleted | `/services/api/claim` and its page |

## Billing

- **The tenant is the billing identity**: one Stripe customer and subscription per hosted tenant, in `tenant_billing`, called directly with Stripe's API. Checkout collects the billing email and address onto the tenant's customer.
- **`billing:manage`** is a tenant permission granted by roles like any other; the server reports it in `access`.
- **Usage:** the daily cron sends `usage` to each hosted server and reports metered usage for subscribed tenants above 5.
- Self-hosted tenants aren't billed. Billing them later needs a rule for offline servers, which can't answer `access` or `usage`.

## APNs

`apns_sign` from any connected server, existing CSR checks, signed with the vendor certificate. Limits per key and per IP. The server records the signing.

## Server

- Delete: publishing (`tenants` snapshots, republish timer, `PublishedEntry`, flattening and its property), `authorize` and the `mattrax-authorize+jwt` type, claim handling and health `unclaimed`.
- Add: `signed_in` forwarding, the `access` handler (property: its answer equals the evaluator's permissions for that identity on every tenant), `purged` on purge, the creator entries above. A refused Cloud Services grant is `403 creator-not-allowed`.
- Health `services`: `{state: off | connected | disconnected, key_id}`.

## `mttx` and web UI

- `mttx init` / `/new` with a services grant refused by the server (`creator-not-allowed`): explain that the operator adds `mattrax:email=<you>` (or `services`) to `MATTRAX_TENANT_CREATORS`.
- Claim hints and pages are removed.

## Simulator properties

- A routing row for (account, key) exists only if that key forwarded a fresh ID token Cloud issued to the account for the key's announced origin.
- For a connected server, an account's dashboard entry equals the server's live `access` answer at that moment; offline servers show no tenants.
- A billing action happens only after a live `access` answer containing `billing:manage` for that tenant.
- A tenant created with a Cloud Services grant was allowed by `MATTRAX_TENANT_CREATORS` or by `tenants:write` on another tenant of that server.
- A delivered `purged` leaves the tenant with no live subscription.
- Enrollment is refused exactly when the server-wide limit applies to the tenant and other devices reach it; stored limits are the newest Cloud sent.
- The server never changes access because of anything Cloud says.

## AGENTS.md (needs approval)

- Cloud Services bullets: accounts; dashboard asks servers live, routed by Mattrax sign-ins; billing per hosted tenant (tenant is the Stripe customer); APNs for connected servers. Remove the Claim bullet.
- Rule: "Cloud Services never evaluates or caches `tenant.access`; it asks the server live over the server's connection."
- Mattrax Cloud rule: Cloud sets `MATTRAX_TENANT_CREATORS=services`.

## Follow-ups

- Billing self-hosted tenants (offline rule).
- Remote access over the same connection.
- Losing the depot loses the server key; a hosted server must never lose it because `tenant_billing` is keyed on it (backup requirement in `apps/mattrax/cloud/README.md`).
- Fan-out latency on `/me/tenants` if accounts span many servers.