# 01. Cloud Services (`apps/landing`)

Depends on: nothing. Builds against the contract below and runs in parallel with part 02.

## Server identity and signed calls

- **Signing scheme.** Server calls keep the existing ML-DSA-65 scheme (`signed.ts`), but the key ID is now the server's key ID instead of `tl_…`. Use the existing derivation from the public key (`services-sdk/src/signing.rs`).
- **Where the key comes from.** Calls under `/servers/me/*` carry the public key. On first contact, Cloud Services inserts a `servers` row (`INSERT … ON CONFLICT DO NOTHING`); after that it verifies against the stored key.
- **`hosted`** is true exactly when the key ID is listed in `HOSTED_SERVER_KEYS`. Read it on every call, so adding a key takes effect without touching rows.
- **Rate limits per server key:**
  - `sync`: 30 per hour;
  - handoff creation: 100 per day;
  - APNs signings: 50 per day, plus 10 per day per approving account.

## `POST /servers/me/sync`

Request:

```json
{ "origin": "https://mdm.example.com", "version": "0.4.0",
  "tenants": [{ "id": "acme", "name": "Acme", "active_devices": 12, "apns_expires_at": 1767225600 }] }
```

Behaviour:

- Updates `servers.version`, `origin` and `last_sync_at`.
- Applies the tenant list:
  - inserts and updates `tenants` rows for every tenant listed;
  - sets `deleted_at` on rows that aren't listed;
  - clears `deleted_at` when a tenant appears again.
- Is idempotent: the request is a full snapshot.

Reply:

```json
{ "tenants": [{ "id": "acme", "hosted": true, "enrollment_limit": 5 }], "warnings": [] }
```

- **`enrollment_limit`** is non-null only for a hosted tenant without a live subscription. It is `FREE_DEVICES_PER_TENANT` (5).
- **Billing data** is never returned to self-hosted servers, because they don't have any.

## Handoffs

A handoff is a request from a server for a person to approve something on mattrax.app.

**State machine** (sans-IO, `transitions!` table mirrored in the model test):

```
created ──approve──▶ approved ──complete──▶ completed
   │                     │
   └──expire (30 min)────┴──▶ expired
```

**`POST /servers/me/handoffs`** (signed by the server key)

- Body: `{tenant: {id, name}, purpose: "apns" | "billing", payload?, requested_by, return_url}`.
- Inserts or updates the `tenants` row, so a handoff never waits for a `sync`.
- `return_url` must be on the origin the server claims. Only the server that asked can complete the handoff, so a spoofed origin is harmless.
- `payload` for `apns` is the CSR, validated up front with the existing `apple.ts` checks.
- `billing` is refused with `not-hosted` for servers not on the hosted list.
- Returns `{id, url}`. The URL is `https://mattrax.app/services/handoff/:id`; the ID is unguessable (128 bits).

**`/services/handoff/:id`** (page; account session)

- Shows the claimed origin, tenant name and ID, who requested it, and what approving does:
  - `apns`: "Mattrax will sign an Apple push certificate request for this tenant."
  - `billing`: continues to the tenant's billing page.
- Marks the origin "as reported by the server", because it is unverified.
- **Approve** calls `POST /handoffs/:id/approve`, which:
  - for `apns`, signs the CSR then (`signPushCsr`), stores the plist in `result` and writes an audit row;
  - upserts `tenant_members`;
  - redirects to `return_url?handoff=<id>`.
- **Gates:**
  - The account's email must be verified. It always is, by sign-in.
  - The per-account limits apply.
  - Expired handoffs show an error.

**`POST /servers/me/handoffs/:id/complete`** (signed by the server key)

- Returns `{state, result}` only for a handoff owned by that server key.
- Moves `approved` to `completed`. It is idempotent: once completed, it returns the same result until `expires_at`.
- Rows are deleted 7 days after expiry.

## Dashboard (`/services`)

- **`GET /me/tenants`** lists the tenants where the account is a member and not expired (see README, open question 1). Each entry has the server origin label, version, last sync, active devices, APNs expiry, warnings and, for hosted tenants, billing status.
- **`/services/t/:server/:tenant`** shows the tenant, its members (removable) and, for hosted tenants, billing.
- **`DELETE /tenants/:server/:tenant/members/:user`** is allowed for any member and emails the removed account.

The organisation pages, the invitations page and the link and link-finish pages are deleted.

## Billing (Cloud only)

- **One Stripe customer per hosted tenant**, held in `tenants.stripe_customer_id`. The Better Auth Stripe plugin uses `referenceId = "<server_id>/<tenant_id>"`, and `authorizeReference` checks membership.
- **One plan:** `cloud`, a per-device metered price. `services-self-hosted` and `syncSelfHostedItem` are deleted.
- **Usage:** the cron sends meter events per hosted tenant, for active devices above 5.
- **`POST /tenants/:server/:tenant/billing`** returns Checkout when there's no subscription and the portal otherwise. The `billing` handoff lands here.
- **`subscription.status`** in `active`, `trialing` or `past_due` counts as live (unchanged).

## Cron and email

- **APNs expiry emails** (30 and 7 days) go to tenant members instead of organisation owners and admins.
- **Device-limit emails** go to members of hosted tenants without a subscription.
- **Servers** that haven't synced in 90 days and have no members are deleted. Tenants with `deleted_at` older than 30 days are deleted. The stale-link grace period and its email are deleted.

## Mattrax SSO

- `customIdTokenClaims` and `customUserInfoClaims` drop `https://mattrax.app/orgs`; `email`, `email_verified` and `name` remain.
- Delete the organisation plugin, the personal organisation on sign-up and `activeOrganizationId`.

## Deleted

- **Services code:** `links.ts`, `link-store.ts`, the platform-key and attestation parts of `platform.ts` and `attestation.ts`, and the self-hosted parts of `billing.ts`.
- **Pages:** `routes/services/link.tsx`, `link-finish.tsx`, `invitations.tsx` and `org/*`.
- **Paths:** `CHECKOUT_RETURN_PATH`, `orgPagePath` and the paths built from it, and `LINK_PAGE_PATH`/`AUTHORIZE_PAGE_PATH`.
- **Config and tables:** the `PLATFORM_KEYS` config, the `tenant_links` and `link_approvals` tables, and the organisation tables (see README).