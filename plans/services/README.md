# Cloud Services: server keys, tenants and accounts

Status: implementing on `oscar/o/tenant-creators` (PR #1122)
Date: 2026-12-25
Builds on `plans/tenant-creators/README.md`. Supersedes `plans/services-simplify/`.

## Goal

Cloud Services knows two things: **Mattrax accounts** and **tenants**. A tenant is keyed by **(server key, tenant ID)**: a tenant always belongs to the server that hosts it. Organisations, tenant links, platform keys and attestation are deleted. Billing moves onto the tenant.

## Decisions (from the owner, 2026-12-25)

| Question | Choice |
|---|---|
| How mattrax.app knows which tenants an account can act on | The server **publishes** each tenant's name and its flattened `provider: mattrax` access entries. Cloud matches the account. Seamless before first sign-in, works offline. |
| Transport | Every replica keeps an outbound **WebSocket** to a **Durable Object** per server key. |
| Who Cloud Services grants tenant creation for | **Hosted** servers: any verified account. **Self-hosted**: the account that **claimed** the server (claim code printed in the server's logs), or any account with `tenants:write` on a tenant of that server. A grant request names the server key; the rule is evaluated for that key only. |
| Who may manage or cancel billing | Online: the server answers `authorize` for `billing:manage` before every billing operation. Offline: anyone the last published access gives `billing:manage`, so billing can still be cancelled after a server is gone. |
| Audit log | **None on Cloud Services.** Operations that act on a tenant first ask the server (`authorize`), and the server keeps any audit record. APNs signings are already recorded by the server. |
| Cloud Services URL | Hardcoded `https://mattrax.app`. Debug builds of the server and `mttx` read `MATTRAX_SERVICES_URL` for local development. Tests inject it through `Settings`/`Context`. |

## Identities

| Identity | Proves itself with | Known on Cloud Services as |
|---|---|---|
| Server | ML-DSA-65 **server key**, generated on first boot, encrypted in the depot (`pki_state` key `services/server_key`, insert-if-absent so racing replicas agree) | Key ID: the existing `SigningKey::fingerprint()` (`sha256:<hex>`) |
| Tenant | Its server | `(server key ID, tenant ID)` |
| Mattrax account | Passkey or email code | Better Auth user |

**Hosted** means the server key ID is in Cloud Services' `HOSTED_SERVER_KEYS` (JSON array). Mattrax Cloud's key ID comes from its health endpoint. `PLATFORM_KEYS`, `MATTRAX_CLOUD_PLATFORM_KEY`, attestation and Cloud mode are deleted.

## Server settings

- `MATTRAX_SERVICES=on|off` (default `on`) replaces `MATTRAX_SERVICES_URL`. `Settings` keeps an internal `services_url: Option<String>` (`None` = off) that tests set directly.
- Debug builds only: `MATTRAX_SERVICES_URL` overrides the URL.
- `MATTRAX_TENANT_CREATORS` rule unchanged (defaults to `services` when Services is on).
- Anything Cloud mode turned on becomes a generic setting (e.g. `MATTRAX_ANALYTICS=on`) or is deleted.

## Connection

- Each replica connects to `wss://mattrax.app/services/connect` at startup when Services is on. No lease: every replica keeps its own socket.
- The connection is a sans-IO machine in `crates/machine` (connecting → authenticating → open → backing off) with a reviewed `transitions!` table; a thin shell does the I/O. `Egress` gains an outbound WebSocket capability so the simulator can drive it. Backoff 1 s → 5 min with jitter from `Clock`/`Entropy`.
- **Upgrade:** the server sends its key ID in the `X-Mattrax-Key-Id` header of the upgrade request; the Worker routes the socket to that key's Durable Object, which refuses the `auth` unless the public key's ID equals it.
- **Handshake:** the Durable Object sends `{type: "challenge", nonce}` (32 random bytes, standard base64). The server replies `{type: "auth", public_key, signature}` (standard base64), the pure ML-DSA-65 signature (empty context) over the UTF-8 bytes of `"mattrax services connect\n"` followed by the 32 raw nonce bytes. The key ID is derived from the public key; there is no registration. A failed `auth` closes the socket with code 4001. Then the server sends `hello`.
- **Framing** after auth, both directions: requests `{id, type, body}`, responses `{id, ok: body}` or `{id, error: {code, message}}`. Requests time out after 10 s.
- **Durable Object** `ServerConnection`, one per key ID (`idFromName`), Hibernation API, any number of sockets. Requests to the server go to the most recently active socket. It updates `last_seen_at` on every frame and on a keepalive alarm while any socket is open. A server is **connected** exactly when `last_seen_at` is within 2 minutes; there is no stored connected flag.
- **Keepalive.** The server sends the text frame `ping` every 30 s; the Durable Object auto-responds `pong`. A ping unanswered for 45 s loses the connection.

### Messages

Rust types live in `crates/services-sdk` (replacing the OpenAPI-generated signed client). Rust tests write JSON fixtures to `crates/services-sdk/fixtures/`, and landing tests parse them, so both sides agree on the wire format.

| Direction | Type | Body | Reply |
|---|---|---|---|
| server → Cloud | `hello` | `{origin, version}` | `{claim_url?, limits}`. `claim_url` is present while the server is unclaimed and self-hosted. `limits` as below. |
| server → Cloud | `tenants` | `{tenants: [{id, name, deleted, access: [{subject? \| email? \| email_domain?, permissions: [string]}]}]}`, a full snapshot of every tenant | `{}`. Cloud replaces every row for this server key. |
| server → Cloud | `apns_sign` | `{tenant_id, csr}` (base64 DER) | `{plist}` |
| Cloud → server | `authorize` | `{id_token, tenant_id, permission, action}`: a Mattrax SSO ID token for the account (`aud` = the server's origin, minted by Cloud), the permission needed and a short action name (e.g. `billing.checkout`) | `{allowed}`. The server verifies the token like a sign-in, evaluates `tenant.access`, and records the decision in its own audit log if it has one. |
| Cloud → server | `limits` | `{version, limit, exempt: [tenant_id]}`: every tenant not in `exempt` may have at most `limit` active devices (`limit` null = no cap) | `{}` |
| Cloud → server | `usage` | `{}` | `{tenants: [{tenant_id, active_devices}]}` |

The server sends `tenants` after `hello`, after every tenant create, delete, restore and deployment activation (spawned, not awaited), and every 15 minutes while the socket is open. If the socket isn't open, nothing is queued: the next `hello` or the next periodic send resends. The periodic send covers changes made on a replica whose own socket is down or that runs with Cloud Services off, and publishes that arrive out of order, while other replicas stay connected.

### Published access

- For each tenant, every `tenant.access` entry on `provider: mattrax` becomes `{subject | email | email_domain, permissions}` with roles expanded to permission names.
- `provider: mattrax` entries may narrow only by `subject`, `email` or `email_domain` (claims are refused: the organisation claim is gone).
- A property test: for any compiled access and any Mattrax identity, the union of permissions from the published entries that match the identity equals what the server's access evaluator grants that identity.
- Cloud's matcher: `subject` = account ID; `email` = the account's verified email (lowercase); `email_domain` = its domain. Unverified emails match nothing. A property test in landing mirrors the rule, and fixtures check both sides on the same cases.

## Cloud Services data (D1, `0001_init.sql` edited in place)

| Table | Columns |
|---|---|
| `servers` | `key_id` PK, `public_key`, `origin`, `origin_confirmed`, `version`, `last_seen_at`, `owner_user_id` (claimer, nullable), `claim_code`, `claim_expires_at`, `limits_version` |
| `tenants` | PK `(server_key, tenant_id)`, `name`, `deleted`, `updated_at`, `stripe_customer_id`, `stripe_subscription_id`, `subscription_status` |
| `tenant_access` | `server_key`, `tenant_id`, `kind` (`subject` \| `email` \| `email_domain`), `value`, `permissions` (JSON); index on `(kind, value)` |
| Deleted | `subscription` (Better Auth Stripe plugin), `user.stripeCustomerId`, `audit_events`, `organization`, `member`, `invitation`, `session.activeOrganizationId`, `tenant_links`, `link_approvals` |

### Routes

| Route | Purpose |
|---|---|
| `GET /services/connect` | WebSocket upgrade to the server key's Durable Object |
| `GET /services/api/me/tenants` | The account's tenants: `[{server_key, tenant_id, name, origin, origin_confirmed, connected, hosted, permissions, subscription, enrollment_limit}]` from `tenant_access`. The tenant page reads its tenant from this list. |
| `POST /services/api/claim {code}` | Claims a server for the signed-in account |
| `POST /services/api/id-token {audience}` | Unchanged shape. ID tokens drop the organisation claim. |
| `POST /services/api/tenant-grants {server_key, tenant_id}` | A services grant for that server key: `aud` is the key's last reported origin and the grant carries `server_key`. Follows the creation rule for that key (`403 not_allowed` otherwise; `404` for an unknown key). |
| `GET /services/tenant-grant?server_key&tenant_id&name` | The browser flow: after sign-in, redirects to `<key's origin>/new#grant=<jwt>&tenant_id=<id>&name=<name>`. |
| `POST /services/api/tenants/:server/:tenant/billing` | Checkout or portal session for the tenant's Stripe customer. Allowed when the tenant is hosted and the server answers `authorize` with `allowed` for `billing:manage`; if the server isn't connected, when the caller has `billing:manage` in `tenant_access` |
| `POST /services/api/stripe/webhook` | Subscription events update the tenant's columns, bump the server's `limits_version` and push `limits` |
| Deleted | `/tenant-links/*`, `/link-approvals/*`, `/me/organizations`, `/orgs/*`, `/links/*`, all signed server HTTP routes |

### Pages

`/services` (tenant list), `/services/t/:server/:tenant` (tenant, connection, billing for hosted tenants), `/services/claim`, plus the existing login, consent, device, tenant-grant, account and vendor pages. Organisation, invitation and link pages are deleted.

### Claiming a self-hosted server

- In the `hello` reply for an unclaimed self-hosted server, Cloud issues `claim_url` = `https://mattrax.app/services/claim?code=XXXX-XXXX` (random code stored on `servers`, valid 24 hours, reissued when expired).
- The server logs the claim URL at `info` on every `hello` while unclaimed. It is never exposed over HTTP.
- `GET /api/v1/health` reports `services: {state: off | connected | disconnected, key_id, unclaimed}`. `unclaimed` is true while the latest `hello` reply carried a `claim_url`, so it is false for claimed and for hosted servers alike; it is the only claim state the server knows.
- Re-claiming is a follow-up.

## Billing

- **The tenant is the billing identity.** Each tenant has its own Stripe customer (`tenants.stripe_customer_id`, created on first checkout, metadata `server_key` and `tenant_id`), and its subscription belongs to that customer. No account is ever a Stripe customer: whoever has `billing:manage` acts on the tenant's customer, and people come and go without moving billing. The billing email and address are collected by Stripe Checkout and kept on the tenant's customer.
- **One subscription per hosted tenant**, stored as `tenants.stripe_subscription_id` and `tenants.subscription_status` from Stripe webhooks. Self-hosted tenants aren't billed yet; the model is the same so they can be later.
- **No Better Auth Stripe plugin.** Its customers are users or organisations, neither of which is the billing identity any more. Cloud Services calls Stripe directly: `POST /services/api/tenants/:server/:tenant/billing` returns a Checkout session (no subscription) or a billing portal session (subscription), both for the tenant's customer, after the `billing:manage` check; a Stripe webhook at `/services/api/stripe/webhook` updates the tenant's subscription columns and pushes `limits`.
- **`billing:manage`**: new tenant permission (`crates/domain`). The server never checks it; it only publishes it.
- **Enrollment limit:** on a hosted server, a tenant without a live subscription (`active`, `trialing`, `past_due`) is limited to 5 active devices. Cloud describes this as one server-wide value, `limits {version, limit: 5, exempt: [subscribed tenant IDs]}`; for a self-hosted server it is `{limit: null, exempt: []}`. `version` is `servers.limits_version`, bumped on every subscription change of that server's tenants. Cloud returns it in the `hello` reply and pushes `limits` on each change. The server stores it as one `pki_state` value (`services/limits`) when its version is newer than the stored one, and folds `limit_for(tenant)` into the tenant's `max_devices`: enrollment is refused with `device-limit-reached` once active devices reach the tighter of the two. Re-enrolling an active device is allowed. The rule is a `tear-pbt` property.
- **Usage:** the daily cron sends `usage` to each connected hosted server and reports metered usage for subscribed tenants above 5.

## APNs

Any connected server can sign: `apns_sign` is validated with the existing checks, signed with the vendor certificate. The server records the signing; Cloud Services keeps no audit row. Rate limit: 20 per server key per day. `not-linked`, `402` and `revoked` are deleted.

## Server deletions

`tenant_service_links` and every depot method for it, link routes and the callback, `services.rs` link and heartbeat code, `cloud.rs`, `state.cloud`, `TenantLinkInfo` and related API types, `mttx services link|unlink`, `crates/client/src/machines/link.rs`. The server UI's link card becomes a Services line: connection state, server key ID, enrollment limit, and a link to `https://mattrax.app/services/t/<key>/<tenant>`.

## `mttx`

- Cloud Services URL hardcoded; debug builds read `MATTRAX_SERVICES_URL`.
- `mttx services status`: connection state, server key ID, claimed, the tenant's enrollment limit.
- `mttx init` with a services grant on an unclaimed self-hosted server explains how to claim it (the URL is in the server's logs).

## Simulator

Fake Durable Object behind the `Egress` WebSocket seam. Actions: connect and disconnect replicas, claim, publish, subscription start and lapse (which push `limits`), `usage`, APNs signing, enrollment against the limit. Properties:

- After a server stays connected, Cloud's `tenant_access` for it equals the server's published access (liveness).
- An account sees a tenant on mattrax.app exactly when the server's last published access matches it (safety).
- Cloud issues a services grant for a self-hosted server only to its claimer or an account with `tenants:write` there.
- A billing action happens only after the server answered `authorize` with `allowed`, or, while the server is disconnected, for an account the last published access gives `billing:manage`.
- Enrollment is refused exactly when the server-wide limit applies to the tenant (not exempt) and other devices reach it.
- The server's stored limits are the ones Cloud Services sent with their version.
- A self-hosted server never receives a limit.
- The server never changes access because of anything Cloud says.

## AGENTS.md (needs approval)

- Remove **Organisation** and **Tenant link**.
- Add **Server key**: "a server's ML-DSA-65 key, stored in the depot, which identifies it to Cloud Services. On Cloud Services a tenant is identified by server key and tenant ID."
- Rewrite the Cloud Services bullets: accounts, tenants published by servers, billing per hosted tenant, APNs for connected servers, claim.
- Rule: "Cloud Services never evaluates `tenant.access`; servers publish what their `mattrax` entries grant."
- Add the `billing:manage` permission to the Permission examples if useful.

## Follow-ups

- Re-claiming a server, and transferring a claim.
- Billing self-hosted tenants.
- Remote access over the same connection.
- Losing the depot loses the server key: the server reappears as a new identity, and a hosted server must never lose it because subscriptions are keyed on it.
## Review hardening (2026-12-25)

- **Grants are bound to a server key.** A grant request names the server key; `aud` is that key's last reported origin and the grant carries `server_key`. The server refuses a grant whose `server_key` isn't its own key ID. A rogue key reporting another server's origin can neither get grants for it nor block it.
- **Origins are confirmed.** After `hello`, Cloud fetches `<origin>/api/v1/health` and marks the origin confirmed when `services.key_id` equals the connecting key. Servers that Cloud can't reach stay unconfirmed: the dashboard labels them, and their tenants are shown only to accounts matched by `subject` or `email`, never by `email_domain`.
- **Limits are versioned.** The server-wide `limits` carries `version` (`servers.limits_version`); the server keeps only the newest it has seen, so a reordered or replayed push can't loosen or tighten it.
- **`authorize` tokens** have `typ: mattrax-authorize+jwt`. `authorize` accepts only that type, and sessions and bearer checks refuse it.
- **Email folding** is ASCII-only on both sides.
- **Purge ends billing.** When a tenant disappears from a snapshot (purged), Cloud cancels its subscription. A snapshot is only published when every tenant in it was read successfully.
- **Rate limits.** Claims: per account and per IP, and claim codes are 12 characters. New keys and APNs signing: per IP as well as per key.