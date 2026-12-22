# 07. Cloud Services app (`apps/landing`)

Depends on: nothing. It builds against the contract in `06-services-server.md` and runs in parallel with every server part.

Identity, sessions, sign-in methods, the OIDC provider, organisations and Stripe subscriptions move to [Better Auth](https://better-auth.com) 1.7.x (the latest stable is 1.7.31). It runs on the existing D1 database, and the code stays in Effect 4 (`effect 4.2.1`). The parts specific to Mattrax stay custom: tenant links and their signing, APNs and vendor certificates, metering, alerts, cron, email templates and the audit log. This is a hard break, so D1 tables may be dropped and recreated.

## Setup

- **Instance.** `src/services/auth.ts` builds the Better Auth instance from a shared `authOptions` with `database: env.DB`. D1 has been supported natively since 1.5, so no Kysely dialect is needed. The same `authOptions` drives `npx auth generate`, whose output is applied as a D1 migration in `apps/landing/migrations/`.
- **Routing**
  - Mount `HttpRouter.add("*", "/services/auth/*", HttpEffect.fromWebHandler(auth.handler))`, and add `/services/auth/*` to `isServicesApiPath` (`src/middleware.ts`).
  - Add only `/.well-known/openid-configuration` and the JWKS path to `runWorkerFirst` (`cloudflare.config.ts:26`), so `public/.well-known/security.txt` stays static. Route both to the provider's metadata helpers.
  - Set the issuer explicitly to `https://mattrax.app`, since `basePath` is `/services/auth`.
  - `/services/link` is a Solid page under `/services/`, which keeps its no-store, no-referrer and frame headers. Its actions are POSTs under `/services/api/v1`.
  - `finishApiResponse` (`S/server.ts:278`) doesn't apply to Better Auth responses.
- **Determinism seams** (part 13): Worker code reads time, randomness and outbound HTTP (Stripe, SES) only through Effect's `Clock`, `Random` and an `HttpClient` layer, never `Date.now`, `crypto.getRandomValues` or `fetch` directly. Better Auth's own internals are exempt.
- **Workers settings:** `advanced.ipAddress.ipAddressHeaders: ["cf-connecting-ip"]` and `advanced.backgroundTasks.handler = waitUntil`.
- **Redirects:** Better Auth's `trustedOrigins` and `callbackURL` replace `servicesNextPath`.
- **Effect helpers.** Each uses tagged errors, mapped once at the router to the existing problem responses:
  - `currentSession`
  - `requireUser`
  - `requireMember(orgId, permission?)`
  - `requireLinkAccess(linkId, permission)`
  - `authApi(fn)`
- **User deletion.** `deleteUser` stays disabled. Organisation owners leave by transferring ownership.

## Plugins

| Need | Plugin | Settings |
|---|---|---|
| Email sign-in | `emailOTP` | 8 digits, 5-minute expiry, `allowedAttempts: 3`. Sends through the existing SES `Mailer`. Signs up on first sign-in. The email copy says "expires in 5 minutes". |
| Passkeys | `@better-auth/passkey` | `rpID: mattrax.app`. Added from the account page. Autofill sign-in. |
| Mattrax SSO | `jwt()` + `@better-auth/oauth-provider` + a `mattrax-server` client discovery | See "Mattrax SSO" below. |
| Organisations | `organization` | Owner, admin and member roles. Invitations by email (new template and accept page) with `requireEmailVerificationOnInvitation: true`. Every user gets a personal organisation on sign-up. |
| Billing | `@better-auth/stripe` | Organisation customers. See "Billing" below. |

Better Auth's `user`, `session` and `verification` tables replace `accounts`, `account_sessions` and `account_login_codes`.

## Mattrax SSO

**The `mattrax-server` client discovery** (`extendOAuthProvider`, `clientDiscovery`):

- **`matches(clientId)`** accepts a bare origin: `https://` on any host, or `http://` on `localhost`, `127.0.0.1` or `[::1]`. No path, query, fragment or credentials.
  - One `isServerOrigin` validator is shared with link origins. Today `normaliseOrigin` allows `http` on any host (`S/common.ts:104-113`).
- **`resolve`** builds the client from the origin alone, with no fetch:
  - `redirect_uris: ["{origin}/auth/sso/callback"]`;
  - `token_endpoint_auth_method: "none"`, so PKCE with S256;
  - scopes `openid email profile offline_access`;
  - the name "Mattrax server".
  - The client is persisted with its `clientDiscoveryId`.
- **`allowInsecureRedirectUri`** is limited to loopback.

**Tokens**

- ES256 keys.
- `refreshTokenReuseInterval: 30`, so a server that retries a refresh after a network error doesn't trigger replay detection. That detection would revoke the person's sessions everywhere on that server.
- The oauth-provider's IP rate limits on `token` and `userinfo` are turned off. Every refresh from Mattrax Cloud comes from a few egress IPs.

**Claims.** `customIdTokenClaims` and `customUserInfoClaims` add:

- `email`, `email_verified` and `name`;
- `https://mattrax.app/orgs`, a list of `<organization_id>/<role>` entries (part 06 contract).

**Filtering by server.** The claim lists only organisations linked to the requesting server, but `customIdTokenClaims` receives only `{user, scopes, metadata}`, and `customUserInfoClaims` receives `{user, scopes, jwt}`. So:

- the `mattrax-server` discovery's `resolve` stores `metadata: {origin}` on the persisted client, and `customIdTokenClaims` reads `metadata.origin`;
- `customUserInfoClaims` reads the client from the access token's `azp` (`client_id`), which is the origin.

Refreshed tokens go through the same hooks. The server falls back to UserInfo when a refresh has no ID token (part 02).

**The consent page** shows "Mattrax server" and the origin prominently. For the origin `https://manage.mattrax.app`, it shows "Mattrax Cloud". It never shows tenant or organisation names from links, because self-hosted origins are unverified (part 06). Consent is asked once per server.

## The link flow (contract in part 06)

**`/services/link` page**

1. Validates the origin with `isServerOrigin`.
2. Requires sign-in, then shows the organisation picker, limited to organisations where the user is owner or admin. It also shows the origin, tenant name and `requested_by`. These are labelled as claims made by that server. A link is hosted when the origin is bound to a platform key in `PLATFORM_KEYS`. For a self-hosted link the page says "Adds $10/month to <org>'s subscription", with the trial status.
3. On approve, stores a draft approval in D1 (`link_approvals`, short random ID, 30-minute expiry). The draft holds the query fields, the organisation and the approver.
   - **Self-hosted:** the organisation needs an active, trialing or past-due subscription. If it has none, Checkout runs through the plugin, with `freeTrial: { days: 30 }` (one per organisation) on the `services-self-hosted` plan, whose `lineItems` carry the licensed item at quantity 1, so Checkout shows the $10. (The plugin ignores `line_items` from `getCheckoutSessionParams`.) Its `successUrl` carries only the draft ID.
   - **Hosted:** no Checkout. Per-account and per-organisation tenant limits are enforced here. They are new: hosted creation has no caps today (`S/cloud.ts:83`).
4. Generates the code, stores its hash on the draft, and redirects to `{origin}/services/link/callback?code=&state=`.

**`POST tenant-links/complete`**

1. **Find the draft and check the request.** It finds the draft by code hash, then checks:
   - `sha256(public_key) == key_sha256`;
   - the signature against `public_key`;
   - that `origin` and `tenant_id` match the draft.
2. **Check hosting.** For a platform origin, a valid platform attestation over every field is required (`PLATFORM_KEYS` binds each key to its origin). Without one, it fails.
3. **Create the link.** Creates a new `tenant_links` row, with a new `link_id`, through `setLinkStatus`. Links are unique by `public_key`. A retry of the same draft and code returns the existing link; the same key with a different draft fails, so a second approver can't take over or silently replace a link.
4. **Idempotent retries.** A retry with the same key and code before the draft expires returns the same response.

**`tenant_links`**

| Group | Columns |
|---|---|
| Identity | `id`, `organization_id`, `server_origin` (unverified unless hosted), `tenant_id`, `tenant_name`, `public_key`, `hosted` |
| State | `status` (`active` or `revoked`), `approved_by`, `approved_at` |
| Heartbeat | `last_heartbeat_at`, `server_origin` (updated from the heartbeat for self-hosted links, after `isServerOrigin` and a check that it isn't a platform origin; otherwise `400` and nothing stored. Hosted links refuse a mismatch), `server_version`, `active_devices`, `apns_expires_at`, `warnings`, `apns_notice_sent` |

There is no uniqueness on `(server_origin, tenant_id)`.

**One status helper.** `setLinkStatus(link, status)` is the only writer of `tenant_links.status`. It writes the status first, then syncs the self-hosted quantity on a best-effort basis: it skips organisations without a live subscription, and a Stripe error never fails the caller. The daily cron repairs anything missed. It is used by `complete`, the dashboard revoke and `DELETE tenant-links/me` (idempotent: an already revoked link returns `204`).

**Dashboard revoke.** Owners and admins can revoke **self-hosted** links on the dashboard. This covers dead servers and moves without the database. The server sees the revoke on its next signed call. Hosted links can't be revoked from the dashboard: they end only when the server purges the tenant.

**Removed**

- **The typed user code:**
  - columns `user_code_hash` and `user_code_attempts`;
  - helpers `USER_CODE_MAX_ATTEMPTS`, `newUserCode`, `resetUserCode`, `recordWrongCode`, `approve` and `deny`;
  - the code form in `routes/services/authorize.tsx`;
  - `GET /tenant-links/:id/summary` and `POST /tenant-links/:id/deny`;
  - the `link_approved` and `link_denied` events.
- **Pending caps:** `PENDING_LINK_CAPS`, `created_ip_prefix` and its indexes. Nothing is stored before a signed-in user approves.
- **Re-keying:**
  - columns `rekey_code_hash`, `rekey_code_expires_at` and `previous_public_key`;
  - endpoints `POST /tenant-links/:id/rekey` and `POST /account/tenants/:id/rekey-code`;
  - helpers `newRekeyCode` and `normaliseCode`;
  - the re-key email.
- **Pending expiry:** `resolveExpiredLink` and the one-hour pending expiry.
- **Cloud endpoints:** the five `/internal/cloud/*` endpoints, `CloudGroup`, `swapHostedKey`, and all of `cloud.ts` except metering.

## Heartbeat, billing status and metering

**`POST tenant-links/me/heartbeat`** stores the heartbeat fields and returns `{billing_status, billing_url?}` from one function, `link_billing(link, org)`. `billing_url` is the organisation's **Add billing** page, returned for `none` and `lapsed`:

| Link | Status | Meaning |
|---|---|---|
| Hosted | `free` | Within the free tier, or no billable devices |
| Hosted | `active` | Subscribed |
| Hosted | `none` | Billable devices but no subscription. A warning only; APNs signing is never refused for hosted links |
| Self-hosted | `active` | Subscription is `active`, `trialing` or `past_due` |
| Self-hosted | `lapsed` | Anything else, including no subscription. `apns/sign` answers `402 {billing_url}` |

The heartbeat makes no Stripe call and always succeeds for an active link.

**Hosted metering**

- The existing daily cron computes each organisation's billable devices as `Σ max(0, active_devices − 5)` over its hosted links.
  - Links with no heartbeat for more than 35 days are left out.
  - The free allowance is per tenant (`docs/pricing.md:51`).
- It reports one meter event per subscribed organisation, with aggregation `last` and identifier `{org}:{date}`. With `last` aggregation, only the final event before the period closes is billed, so daily is enough.
- `ensureCloudPrice` (`scripts/stripe-sync.mjs:229-236`) becomes a flat per-unit metered price. The subtraction above is the only free allowance; a graduated price would give it twice.
- `reportMeterEvent` (`S/stripe.ts:278`) stays.

**Notices**

- **Device limit:** when a hosted organisation without a subscription is billable, owners and admins get the Cloud device-limit email once per calendar month (`organization.device_limit_notice_month`).
- **APNs expiry:** owners and admins are emailed 30 and 7 days before `apns_expires_at`, tracked in `apns_notice_sent`.

**Removed:** the `Mattrax-Billing-Status` header (`S/signing.ts:20`, `S/billing.ts:43`).

**Dashboard:** the pages that show links, members, billing and the account are part 12.

## Custom Services endpoints for the UI

Under `/services/api/v1`, authenticated by the Better Auth session cookie. Mutations require a same-origin `Origin`. Everything else the UI needs comes from Better Auth's own endpoints.

| Endpoint | Guard | Returns or does |
|---|---|---|
| `GET me/organizations` | `requireUser` | `[{organization, role}]` for every membership. `organization.list` doesn't include roles. |
| `GET orgs/:org/links` | `requireMember(org)` | The organisation's links with the heartbeat fields, plus `billable_devices` computed live from `tenant_links` (`Σ max(0, active_devices − 5)` over hosted links seen within 35 days). |
| `GET links/:id` | `requireLinkAccess(id, read)` | One link, with its approver. |
| `POST links/:id/revoke` | `requireLinkAccess(id, revoke)`: owner or admin, self-hosted only | `setLinkStatus(revoked)`. |
| `POST link-approvals` | `requireUser`; owner or admin of the chosen organisation, checked on the server | Creates the draft from the `/services/link` query and the organisation. Returns either the redirect to the callback (code issued) or a Checkout URL. |
| `POST link-approvals/:id/finish` | `requireUser`, the draft's approver | After Checkout's `successUrl`. Re-checks the subscription, issues the code and returns the callback redirect. |

Replaced: `GET /account`, `/account/tenants` and `/account/tenants/:id` (`S/api.ts:311-327`).

## Billing

**One subscription per organisation.**

- `referenceId` is the organisation ID, with `customerType: "organization"`. `authorizeReference` allows owners and admins.
- The plugin has two plans on the same metered Cloud device `priceId`, both with `freeTrial: { days: 30 }`:
  - `services`, used by **Add billing**;
  - `services-self-hosted`, used by the self-hosted link approval, with `lineItems: [{price: licensed, quantity: 1}]`.
  - `link_billing`, `setLinkStatus` and the cron treat either as the organisation's subscription. Checkout accepts metered prices without a quantity.
- `setLinkStatus` manages the licensed self-hosted item ($10 a month): it adds the item when the first self-hosted link activates in an organisation that subscribed through **Add billing** (the approval page has already shown the price), keeps its quantity equal to the number of active self-hosted links, and removes it at zero.
- **Two Checkout entry points, both through the plugin:**
  - the self-hosted link approval;
  - **Add billing** on the organisation dashboard, which is the `billing_url` in hosted warnings and in the device-limit email.
- Cloud-only organisations pay only for devices beyond the free tier. Organisations with self-hosted links also pay $10 a month per link.
- Don't set `seatPriceId`, which would count members. Treat the plugin's `seats` as informational.

**Webhook.** It moves to `/services/auth/stripe/webhook`. Update `scripts/stripe-sync.mjs:34`, its event list and the CI secret (`.github/workflows/ci.yaml:178`).

**Daily cron**

- `resyncSubscriptions` stays, because the plugin trusts webhook event bodies.
- Quantities and the licensed item are recomputed, which also repairs D1 writes that aren't atomic.
- A **self-hosted** link that is `active` but has never sent a heartbeat within 72 hours of completion (so at most 96 hours after it, given the daily schedule) is revoked. Hosted links are never revoked by the cron: they end only at purge, and one that never heartbeats bills nothing, because hosted billing comes from `active_devices`. Links that have heartbeated once are never revoked by the cron, and 72 hours outlasts any plausible partition between a healthy server and Cloud Services. It is revoked through `setLinkStatus`. This cleans up a link completed here whose server crashed before writing its row (part 14), so it never bills.

**Trials:** one per organisation. Anyone can create organisations, which is the same exposure as today's 30 free days per link. Accepted.

**Deleting an organisation** is blocked while it has active links (a custom `beforeDeleteOrganization`) or a live subscription (the plugin).

**Removed**

- **Columns:** `tenant_links.stripe_*`, `checkout_session_id`, `stripe_checked_at` and `accounts.stripe_customer_id`.
- **Functions:** `ensureCustomer`, `checkoutUrl`, `checkoutReturn`, `activateFromSession`, `syncSubscription`, `handleStripeWebhook`, `claimStripeCheck` and `billingHeader`.
- **Endpoints:** `createTenantCheckout` and `createPortalSession`. The plugin's billing portal replaces them.
- **Constants:** `STRIPE_WEBHOOK_PATH` and `CHECKOUT_RETURN_PATH`.
- **Most of** `stripe.ts` and `billing.ts`.

## Rate limiting

There is one Effect `RateLimit` service over the Cloudflare bindings: `AUTH_LIMIT` (100 per 60 seconds), `AUTH_STRICT` (5 per 60 seconds) and `BURST_LIMIT`. Each call chooses whether to fail open or closed.

- **Better Auth.** `customStorage.consume` maps `rule.max ≤ 5` to `AUTH_STRICT` and anything else to `AUTH_LIMIT`. That covers plugin rules such as `emailOTP`'s 3 per 60 seconds. It fails closed, and returns `retryAfter: 60`.
- **Email codes.** A `hooks.before` on the email-code send route also limits by email address.
- **Signed server calls** (`/services/api/v1/tenant-links/*`) and Mattrax SSO's `token` and `userinfo` aren't limited by IP.

## Email (SES, the Worker's own)

**Sent:**

- sign-in codes and organisation invitations;
- vendor certificate renewal and vendor key alerts;
- the Cloud device-limit email;
- APNs expiry emails.

**Removed:**

- the tenant email API (`POST /tenants/me/email`, `sendEmail`);
- `TENANT_CAPS` and `SELF_HOSTED_SENDER`;
- the `login_code` template;
- in `audit_events`, the reservation columns (`state`, `reserved_at`, `request_id`, `body_sha256`, `recipient`) and the `recipient` index;
- `takeOver`/`release`/`complete` and `RESERVATION_STALE_SECONDS`;
- the `login_code_sent` event.

The `email_sent` event stays for the Worker's own email. A plain daily count of `apns_signed` per link enforces the signing cap. Signing needs no idempotency, because the server stores a row only on success.

**Audit:** `audit_events` records `user_id` and `organization_id`. Sign-in events come from Better Auth `databaseHooks`.

## Implementation order

1. The Auth service, D1 schema, routing and `isServerOrigin`.
2. `emailOTP` and passkeys. Remove `accounts.ts`, keeping `requireSameOrigin` for the vendor upload. The pages are part 12.
3. Organisations, invitations, member management, and organisation-owned links with `requireLinkAccess`.
4. Stripe: the two plans, Add billing, the licensed item managed by `setLinkStatus`, and the webhook move.
5. Mattrax SSO: discovery, consent, claims and `/.well-known`.
6. The link drafts, `complete`, `DELETE tenant-links/me`, the heartbeat, daily metering, the revoke endpoint and emails. The pages are part 12. Remove `/internal/cloud/*` and the tenant email API.
7. Tests and docs:
   - rewrite `services.test.ts`, `links.test.ts`, `openapi.test.ts` and `test-support.ts`;
   - add the property tests and the `test/services.tear.ts` model test from part 13;
   - delete `cloud.test.ts`;
   - delete `stripe.fake.ts` if Stripe test mode or a fetch mock covers it;
   - update `apps/landing/README.md:95-126` and `docs/pricing.md`.