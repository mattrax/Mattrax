# Services simplification plan

Status: draft for review
Date: 2026-12-23

## The problem

Connecting a server to Mattrax Cloud Services currently means linking each tenant separately. The link flow touches every part of the system:

- **Server:** a sealed ML-DSA seed in `state`.
- **mattrax.app:** an approval page, an organisation picker, an optional Stripe Checkout detour, a code redirect and a signed `complete` call.
- **Cloud mode:** a platform attestation in cloud mode.
- **Two checks:** an approver check and an organisation grant in genesis.

Tenant creation rides on the same flow, so `POST /tenants` returns `awaiting_approval` and `mttx init` has to poll. APNs signing only works for linked tenants, and a lapsed payment turns into a 402.

All of this exists to answer three questions:

- which server is this;
- which people care about its tenants;
- who pays.

The new design answers them with less code:

- **Which server:** a key the server already has.
- **Which people:** the ones who explicitly approved something from that tenant.
- **Who pays:** only Mattrax Cloud tenants pay.

## The model in one page

There are three identities and one interaction.

| Identity | Proves itself with | Used for |
|---|---|---|
| **Server** | An ML-DSA-65 key derived from `MATTRAX_SECRET_KEY` | Every machine-to-machine call to Cloud Services |
| **Person on a server** | A session from a server or tenant provider (unchanged) | Everything on the server |
| **Mattrax account** | Passkey or email code on mattrax.app | Approving handoffs, the dashboard, Cloud billing, Mattrax SSO |

**Handoff:** whenever a person on a server needs Cloud Services to do something that needs a human (signing an APNs request, managing Cloud billing), the server asks Cloud Services for a handoff. The person opens it, signs in with a Mattrax account and approves it, and is sent back. The server then completes it with a call signed by its key.

Several rules follow from this.

**Servers**

- **Cloud Services learns about servers lazily.** The first signed call from a new key creates its record. There is no link, registration or approval step.
- **The server tells Cloud Services what exists, and Cloud Services never configures the server.** An hourly `sync`, also run after tenant create, delete and rename, reports the server's tenants. The reply carries only limits, such as Cloud's enrollment limit.

**Tenant members on mattrax.app**

- **Who they are:** the accounts that approved a handoff for that tenant. They see it on the dashboard, get its APNs expiry emails and, on Cloud, can pay for it.
- **They grant nothing on the server.** Access to a tenant is decided only by `tenant.access`, as today.

**Mattrax Cloud**

- **It is a server whose key is on the hosted list.** Cloud Services has a `HOSTED_SERVER_KEYS` setting, and hosted tenants are billed per device.
- **The server has no Cloud mode.** `MATTRAX_CLOUD_PLATFORM_KEY`, platform attestation and every `state.cloud` branch go away. The behaviour that differed becomes generic settings:
  - `MATTRAX_LOGIN_CLAIM=*` lets anyone signed in create tenants;
  - `MATTRAX_ANALYTICS=on` turns on analytics;
  - the enrollment limit arrives in the `sync` reply.

**What goes away**

- Organisations disappear from Cloud Services. Mattrax SSO no longer issues the `https://mattrax.app/orgs` claim. Teams grant access in `tenant.access` by email or email domain.
- Self-hosted use of Cloud Services is free, with no Stripe at all. Abuse of APNs signing is limited because every signing is approved by a verified Mattrax account, with rate limits on top.

**Tenants**

- **Multi-tenant everywhere, created synchronously.** `POST /tenants` validates and writes genesis, starts a `sync`, and returns the tenant.
- **Who may create tenants is unchanged:** server sign-in plus `MATTRAX_LOGIN_CLAIM`.

### Why no origin verification is needed

Cloud Services never verifies a server's claimed origin, and nothing depends on it:

- **Records are keyed by the server key.** The origin is only a label.
- **Dashboard visibility comes from approvals.** You see a tenant only after you approved a handoff for it, so a fake server can't put itself in front of anyone who didn't click through.
- **Handoff results go back to the key that asked.** A handoff for a spoofed origin redirects the browser to the real origin. That server doesn't know the handoff, so it does nothing.

## Decisions

| Decision | Choice |
|---|---|
| Payment | Delete self-hosted billing. Cloud keeps per-device billing, one Stripe customer per tenant. |
| Server identity | Key derived from `MATTRAX_SECRET_KEY`, created lazily on Cloud Services by the first signed call. |
| Organisations | Removed from Cloud Services and from Mattrax SSO claims. |
| Who sees a tenant on mattrax.app | Accounts that approved a handoff for it. |
| APNs gate | Each signing is a handoff approved by a verified Mattrax account, with rate limits per server and per account. |
| Self-hosted tenancy | Multi-tenant everywhere. One code path. |
| Unpaid Cloud tenant over 5 active devices | New enrollments are refused; existing devices keep working. |
| Cloud mode | Removed. Hosting is a Cloud Services setting, not a server mode. |
| Migration | None. Edit `0001_init.sql` in place on both sides. |

## Database: before and after

### Server depot (`crates/depot-sqlite`, `crates/depot-mysql`)

| Table | Before | After |
|---|---|---|
| `tenant_service_links` | One row per linked tenant: link ID, status, encrypted private key, billing status and URL, last heartbeat, last error | **Deleted** |
| `tenants` | — | **Adds** `enrollment_limit INTEGER NULL`, set from the `sync` reply |
| `services_sync` | — | **New**, one row: `synced_at`, `last_error`. Shown as a warning in the UI and in `mttx`. |
| `apple_apns_requests` | `state` covers pending to signed to imported | **Adds** `handoff_id TEXT NULL` and the state `awaiting_approval` |
| `tenant_grants` | Rows for the organisation claim in linked genesis | Unchanged, but genesis no longer writes organisation rows |

The server stores no Cloud Services keys, because its key is derived. `Depot::tenant_create` loses its `link` argument, and the purge transition loses its link outcome.

### Cloud Services D1 (`apps/landing/migrations/0001_init.sql`)

| Table | Before | After |
|---|---|---|
| `organization`, `member`, `invitation` | Better Auth organisation plugin | **Deleted** (plugin removed) |
| `session.activeOrganizationId`, `organization.stripeCustomerId` | Organisation context and billing | **Deleted** |
| `tenant_links` | One row per link: org, origin, tenant, public key, hosted, status, approver, heartbeat fields | **Replaced** by `servers` and `tenants` |
| `link_approvals` | Draft approvals across Stripe Checkout | **Replaced** by `handoffs` |
| `servers` | — | **New:** `id` (key ID), `public_key`, `hosted`, `origin` (label), `version`, `created_at`, `last_sync_at` |
| `tenants` | — | **New**, primary key `(server_id, tenant_id)`: `name`, `active_devices`, `apns_expires_at`, `apns_notice_sent`, `warnings`, `deleted_at`, `stripe_customer_id` |
| `tenant_members` | — | **New**, primary key `(server_id, tenant_id, user_id)`: `last_approved_at` |
| `handoffs` | — | **New:** `id`, `server_id`, `tenant_id`, `purpose` (`apns` or `billing`), `payload` (CSR), `requested_by`, `return_url`, `state`, `approved_by`, `result`, `expires_at` |
| `subscription` | `referenceId` = organisation | `referenceId` = the `tenants` row (Cloud only) |
| `audit_events` | `organization_id`, `tenant_link_id` | `server_id`, `tenant_id` |
| `vendor_*`, Better Auth core and OAuth tables | — | Unchanged |

## API: before and after

### Server API (`crates/api`)

| Endpoint | Before | After |
|---|---|---|
| `POST /tenants` | `created` or `awaiting_approval {approve_url}`; takes `return_to` | Always `created`. `return_to` removed. |
| `GET /tenants/:tenant` | `link: {id, status, billing_status, billing_url, last_error}` | `services: {enrollment_limit, last_sync_at, last_error}` |
| `POST /tenants/:tenant/services/link` | Start a link | **Deleted** |
| `DELETE /tenants/:tenant/services` | Unlink | **Deleted** |
| `GET /services/link/callback` | Link callback (browser) | **Replaced** by `GET /services/handoff/callback?handoff=` |
| `POST /tenants/:tenant/apple/apns/requests` | Generates the key and CSR, signs synchronously and returns the plist. Errors: 402, 503, `not-linked`. | Generates the key and CSR, opens an `apns` handoff and returns `{request_id, approve_url}`. |
| `GET /tenants/:tenant/apple/apns` | Active certificate and any pending request | Also shows `awaiting_approval` with `approve_url` |
| `POST /tenants/:tenant/services/billing` | — | **New** (needs `tenants:write`). Opens a `billing` handoff and returns `{approve_url}`. Refused with `409 not-hosted` unless Cloud Services reports the tenant as hosted. |
| Device enrollment endpoints | — | Refused with `enrollment-limit` once active devices reach `enrollment_limit` |
| `ProblemDetails.billing_url`, `402 billing-required` | — | **Deleted** |
| `GET /api/v1/health` `services` | `off`, `self-hosted` or `cloud` | `off` or `on` |

### Cloud Services API (`apps/landing/src/services/api.ts`)

| Endpoint | Before | After |
|---|---|---|
| `POST /tenant-links/complete` | Signed by the new link key; attested on Cloud | **Deleted** |
| `POST /tenant-links/me/heartbeat` | Per link, hourly | **Replaced** by `POST /servers/me/sync` (signed by the server key; covers every tenant) |
| `POST /tenant-links/me/apns/sign` | Signs immediately if paid | **Replaced** by the `apns` handoff |
| `DELETE /tenant-links/me` | Unlink | **Deleted** (a tenant missing from `sync` is marked deleted) |
| `GET /me/organizations`, `GET /orgs/:org/links`, `GET /links/:link`, `POST /links/:link/revoke` | Organisation dashboard | **Replaced** by `GET /me/tenants`, `GET /tenants/:server/:tenant`, `DELETE /tenants/:server/:tenant/members/:user` |
| `POST /link-approvals`, `POST /link-approvals/:id/finish` | Approval and Checkout | **Replaced** by `GET /handoffs/:id` and `POST /handoffs/:id/approve` (account session) |
| — | — | **New**, signed by the server key: `POST /servers/me/handoffs` and `POST /servers/me/handoffs/:id/complete` |
| — | — | **New**, account session: `POST /tenants/:server/:tenant/billing` (Stripe Checkout or portal, Cloud tenants only) |
| Stripe webhook | Organisation subscriptions | Tenant subscriptions |

## What gets smaller

The figures below are LOC estimates from the current tree.

| Area | Removed or replaced | Rough LOC |
|---|---|---|
| Server | Link start, finish, complete and unlink, attestation, the approver check and org grants in `services.rs` (673 → ~300), `handlers_services.rs` (290 → ~100), `cloud.rs` (63) | -600 |
| Client and `mttx` | The `link` machine (255), the init machine's `AwaitingLink` state, and `mttx services link`/`unlink` | -400 |
| Cloud Services | `links.ts` (364) and `link-store.ts` (422) become ~350 of handoff and sync code. `platform.ts` loses platform keys, and `billing.ts` loses the self-hosted plan. The link, link-finish, invitations and organisation pages (~900) become a tenant list and tenant page (~350). | -1,300 |
| Tests | The link model tests, `sim/properties/links.rs` and the parts of `sim/services.rs` that model links and organisations, replaced by smaller handoff and sync models | net smaller |

Concepts removed: tenant link, organisation, linked creation, Cloud mode, platform attestation, approver check and organisation claim.

Concepts added: server identity and handoff.

## Parts

| # | Part | Depends on | Parallel with |
|---|---|---|---|
| 01 | [Cloud Services](01-cloud-services.md) | — | 02 (through the contract in this README and in 01) |
| 02 | [Server](02-server.md) | — | 01 |
| 03 | [CLI and web UI](03-clients.md) | 02 | 01 |
| 04 | [Tests, docs and AGENTS.md](04-tests-docs.md) | 01, 02, 03 | — |

## Needs approval

These change `AGENTS.md`, whose concepts need explicit approval:

- Remove **Organisation** and **Tenant link**.
- Add **Server identity** and **Handoff**, as defined in the model above.
- Rewrite the Mattrax Cloud Services bullets:
  - drop "billing: one Stripe subscription per organisation";
  - add "billing for Mattrax Cloud tenants";
  - drop organisations from the dashboard;
  - APNs signing is approved per request.
- Replace the architecture rule about `MATTRAX_CLOUD_PLATFORM_KEY` with: "Mattrax Cloud is a server whose key Cloud Services lists as hosted."

## Open questions

These are my recommendations, to confirm:

1. **Tenant membership expiry.** Membership lapses 13 months after the account's last approval for that tenant, which covers a yearly APNs renewal. Any member can remove any other member, and the removed member is emailed. Otherwise someone who left the company keeps seeing the tenant forever.
2. **Rotating `MATTRAX_SECRET_KEY` changes the server's identity.** Self-hosted tenants simply appear again under the new key, and their members approve once more on the next handoff. Cloud must never rotate without moving `tenants` rows on Cloud Services, which is a manual, operator-only script. The alternative, storing a random key in the depot, adds state and buys little.
3. **Garbage collection.** Cloud Services deletes servers that haven't synced in 90 days and have no members. Tenants missing from a `sync` are marked `deleted_at` and purged after 30 days.
4. **Analytics.** Use `MATTRAX_ANALYTICS=on` rather than inferring analytics from hosting.