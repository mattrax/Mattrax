# Mattrax Cloud Services on Better Auth

Status: planning
Date: 2026-12-22
Related: `OIDC_PLAN.md` (Mattrax SSO, servers as OIDC relying parties)

## Summary

Move all identity, sessions, sign-in methods, the OIDC provider and Stripe customer and subscription handling in `apps/landing` to [Better Auth](https://better-auth.com) (1.7.x), backed by the existing D1 database. What stays custom is the part that is specific to Mattrax: tenant links and their ML-DSA request signing, APNs vendor signing, vendor certificates, the Cloud platform API, metered usage, alerts and the audit log.

## Goals

- Delete hand-written auth code (login codes, sessions, cookies, rate limits on sign-in) and the Stripe customer, checkout and webhook code, and use maintained, reviewed implementations instead.
- Make mattrax.app a standard OIDC provider (Mattrax SSO) with dynamic client metadata, so Mattrax servers need no registration step.
- Add passkeys alongside email codes with almost no custom code.
- Keep Effect as the way Services code is written.
- Move tenant links and billing to organisations, with member invitations, so a team manages access and billing together.
- Let a tenant make every member of its connected organisation an administrator through a generic claim rule (`OIDC_PLAN.md` section 2a).

This is a greenfield project with no users. Every change is a hard break with no backwards compatibility or migration code. Existing D1 tables may be dropped and recreated.

## Research findings

- **Effect integration.** Better Auth's [Effect guide](https://better-auth.com/docs/integrations/effect) targets Effect 4.
  - It mounts the handler with `HttpRouter.add("*", "/api/auth/*", HttpEffect.fromWebHandler(auth.handler))`.
  - It reads sessions with `Effect.tryPromise(() => auth.api.getSession({ headers }))`.
  - It has no service, layer or error mapping.
  - `@alchemy.run/better-auth` was ruled out: it needs the Alchemy runtime and deploy step, and pins an Effect 4 beta.
- **D1.** Better Auth runs on Workers (it needs `nodejs_compat`, which `cloudflare.config.ts` already sets). D1 can be used through Kysely's D1 dialect (Kysely is already a Better Auth dependency). Better Auth 1.5 lists native D1 support; the exact way to pass the binding needs checking during implementation. D1 has no interactive transactions, so multi-step writes aren't atomic. The Better Auth CLI can't reach D1. Generate the SQL with `npx auth generate`, then apply it as a D1 migration in `apps/landing/migrations/`.
- **OIDC provider.** `@better-auth/oauth-provider` (with `jwt()`) is an OAuth 2.1 and OIDC provider. It covers discovery, JWKS, ID tokens, UserInfo, authorization code flow with PKCE S256 only, public clients (`token_endpoint_auth_method: "none"`), consent, revocation, introspection and DPoP. The old `oidcProvider` plugin is superseded.
  - By default the email claims are only in UserInfo. Add them to the ID token with `customIdTokenClaims`.
  - The JWT plugin chooses the signing algorithm.
- **Custom client discovery.** `oauthProvider` accepts a `clientDiscovery` extension, registered from a plugin with `extendOAuthProvider`. It has `id`, `matches(clientId)` and `resolve(ctx, clientId, existing)`, and `getClient()` calls it for client IDs it doesn't know. `resolve` may build the record itself with no fetch. The CIMD plugin (`@better-auth/cimd`) is one such discovery, but it fetches the `client_id` URL and refuses private and loopback hosts, so it doesn't fit self-hosted servers. Consent and token rows have a foreign key to `oauthClient`, so the resolved client is saved as a row there.
- **Email and passkeys.**
  - `emailOTP` (`better-auth/plugins`): `sendVerificationOTP({ email, otp, type })` and `POST /sign-in/email-otp`. It creates users on first sign-in unless `disableSignUp` is set.
  - `@better-auth/passkey` provides passkeys with conditional UI (autofill).
- **Stripe.** `@better-auth/stripe` handles Stripe customers, Checkout, the billing portal, verified webhooks at `/stripe/webhook`, and a `subscription` table.
  - It covers subscriptions only, with one live subscription per `referenceId`.
  - A custom `referenceId` is supported, with `authorizeReference` for access checks.
  - Trials are limited to one per account, and that can't be changed.
  - Metered usage reporting (meter events) isn't covered.
- **Workers caveats.**
  - Set `advanced.ipAddress.ipAddressHeaders: ["cf-connecting-ip"]`, or every client shares one rate-limit bucket.
  - Pass `waitUntil` as `advanced.backgroundTasks.handler`.
  - Don't use KV for `secondaryStorage`.
  - Rate limits must use the database or custom storage, not memory.

## Design

### Better Auth with typed Effect helpers

Follow the Effect guide, and add a small set of typed helpers so handlers don't repeat session, membership and error logic.

- **`src/services/auth.ts`** builds the Better Auth instance from the shared `authOptions` and the D1 binding, which comes from `cloudflare:workers` `env`, as `worker.ts` does today.
- **Mounting:** `ServicesRoutes` adds `HttpRouter.add("*", "/services/auth/*", HttpEffect.fromWebHandler(auth.handler))`. The `basePath` is `/services/auth`. The OIDC discovery routes at `/.well-known/*` use the provider's metadata helpers.
- **Helpers** (Effect functions with tagged errors, used by every handler):
  - `currentSession`: `Option<Session>` for the request.
  - `requireUser`: the session's user, or fails with `Unauthorized`.
  - `requireMember(orgId, permission?)`: the user's membership, checked with `auth.api.hasPermission`, or fails with `Forbidden`.
  - `requireLinkAccess(linkId, permission)`: loads the link, then `requireMember` on its organisation.
  - `authApi(fn)`: wraps an `auth.api.*` call in `Effect.tryPromise` and turns Better Auth `APIError` into `AuthApiError { status, code, headers }`, keeping `Set-Cookie`.
- **Errors:** one mapping from the tagged errors to the existing problem responses in `server.ts`, applied once at the router.

The same `authOptions` is used for `npx auth generate`, so the generated D1 migration always matches the plugins in use. Tests run the real handler against Miniflare D1.

### Plugins

| Need | Plugin | Notes |
|---|---|---|
| Email sign-in | `emailOTP` | Sends through the existing SES `Mailer` with the existing email layout. 8-digit codes to match today's UI. Sign-up on first sign-in. |
| Passkeys | `@better-auth/passkey` | `rpID: mattrax.app`. Added from the account page, with autofill sign-in. |
| Mattrax SSO | `jwt()` + `@better-auth/oauth-provider` + our `mattrax-server` client discovery | Issuer `https://mattrax.app`. ES256 keys. `email`, `email_verified` and `name` in the ID token. Public clients only. Dynamic registration and CIMD are off. Consent page shown the first time per server. |
| Organisations | `organization` | Owner, admin and member roles. Invitations by email through SES, with a new invitation email template and an accept page. `requireEmailVerificationOnInvitation: true`. Every new user gets a personal organisation on sign-up. |
| Billing | `@better-auth/stripe` | Organisation customers (`organization: { enabled: true }`). Described below. |
| Rate limits | built in, with Cloudflare Rate Limiting bindings | See "Rate limiting" below. No `rateLimit` table. |

Better Auth's `user` table replaces `accounts`. Its `session` table replaces `account_sessions`, and `verification` replaces `account_login_codes`. `tenant_links.account_id` becomes `organization_id`, and audit events record both the user and the organisation.

### Rate limiting

Better Auth's `rateLimit.customStorage` takes one function, `consume(key, rule) → { allowed, retryAfter }`, which must check and count in a single step. A Cloudflare Rate Limiting binding's `limit({ key }) → { success }` fits it.

**Binding limits:**

- Each binding has a fixed `limit` and a `period` of 10 or 60 seconds.
- Counting is approximate and separate for each Cloudflare location.
- It doesn't report a reset time.

**Design:**

- Two bindings, in `cloudflare.config.ts` next to the existing `BURST_LIMIT`:
  - `AUTH_LIMIT`: 100 per 60s, for general auth routes.
  - `AUTH_STRICT`: 5 per 60s, for sending email codes, verifying codes, passkey ceremonies and the OAuth token endpoint.
- `customRules` only ever returns one of those two shapes, `{ window: 60, max: 100 }` or `{ window: 60, max: 5 }`. `consume` picks the binding by `rule.max`, and fails closed on an unknown rule.
- `retryAfter` is the period (60), because the binding doesn't say when the limit resets.
- Keys are Better Auth's IP plus path, with `advanced.ipAddress.ipAddressHeaders: ["cf-connecting-ip"]` and IPv6 grouped by `/64`.
- A `hooks.before` on the email-code send route also limits by the email address through `AUTH_STRICT`, so one person's inbox can't be flooded from many IPs.
- If the binding throws, auth routes are refused (fail closed). This is unlike `BurstLimit`, which lets requests through.

**Why this is enough:**

- These limits slow down abuse. They aren't a security boundary.
- Guessing a code is already stopped in the database: `emailOTP` `allowedAttempts: 3` per code, and codes expire after 5 minutes.
- So per-location, approximate counting is acceptable, and the `rateLimit` table and its writes go away.
- If a strict global limit is ever needed, the Cloudflare docs point to a Durable Object behind the same `consume` function.

### Mattrax SSO and the Rust server (changes to `OIDC_PLAN.md`)

**The Mattrax server client.** A small plugin adds a `clientDiscovery` with `id: "mattrax-server"`:

- **`matches(clientId)`:** `clientId` is a bare origin. That means `https://` on any host, including private names and addresses, or `http://` on `localhost`, `127.0.0.1` or `[::1]`. It has no path, query, fragment or credentials.
- **`resolve`:** builds the client from the origin alone and never fetches anything:
  - `redirect_uris: ["{origin}/auth/sso/callback"]`
  - `token_endpoint_auth_method: "none"` (public client with PKCE)
  - scopes `openid email profile offline_access`
  - `client_name` "Mattrax server"

  It saves the record to `oauthClient` the first time it sees an origin, because consent and refresh tokens reference it. Afterwards it reuses the row.
- **`allowInsecureRedirectUri`** accepts only loopback hosts.

There is no registration step and nothing for anyone to manage. The `oauthClient` table is part of the OAuth provider plugin anyway. These rows are derived from the `client_id`: deleting one only means the person sees consent again.

**What protects it:** mattrax.app sends codes only to `{client_id origin}/auth/sso/callback`, and the ID token's `aud` is that origin. A site can claim to be a Mattrax server at its own origin, but never at someone else's. That's the same guarantee CIMD gives, without the fetch.

**What the consent and approval pages show.** The client is always presented as **Mattrax server** with its origin shown prominently (`mdm.acme.com`, or "localhost:9005 on this computer").

- If a tenant link has that `server_origin`, the page also shows the verified details from Cloud Services: tenant name, organisation, last heartbeat.
- Otherwise it says the server isn't connected to Cloud Services.
- A name the server picked itself is never shown, because anyone can choose one.

**Localhost.** Every `http://localhost:9005` is the same client, so one person's development servers on one machine share consent and token audience. That's acceptable for loopback.

**Changes on the Rust server:**

- A single fixed SSO callback, `/auth/sso/callback`, replaces `/auth/sso/{key}/callback`. The provider is carried in the signed `state`.
- In tenant configuration, Mattrax SSO is an ordinary OIDC provider with `client_id` set to the server's `public_url`, which `mttx init` fills in. Nothing in the server is specific to mattrax.app.
- **Organisation claim:** `customIdTokenClaims` and `customUserInfoClaims` add `https://mattrax.app/orgs`. It lists the user's organisations that own a tenant link whose `server_origin` equals the `client_id`. A tenant gives its organisation's members a role with an access entry:

  ```yaml
  access:
    - role: administrator
      provider: mattrax
      claims: { "https://mattrax.app/orgs": org_123 }
  ```

### Billing by organisation with the Stripe plugin

- **The organisation is the Stripe customer.** Each organisation has one subscription, with the organisation ID as `referenceId` and `customerType: "organization"`. `authorizeReference` allows owners and admins.
- **One subscription covers every link the organisation owns:**
  - a self-hosted item at $10/month, whose quantity is the number of active self-hosted links;
  - a metered Cloud device item for hosted links.

  The plugin creates the subscription through Checkout. Our code updates the self-hosted quantity when a link activates or is revoked, and turns heartbeat device counts from hosted links into meter events. Both are small Stripe API calls. The `/internal/cloud/*` usage and provisioning endpoints are replaced by the heartbeat and the connect flow.
- **Hosted (Cloud) links belong to an organisation too.** The separate per-link customer is removed (`tenant_links.stripe_customer_id`).
- **Trial:** the plugin's `freeTrial: { days: 30 }` gives one trial per organisation, replacing the 30 free days per link.
- **Billing checks** on signed server calls (`requireBilling`, `Mattrax-Billing-Status`) read the organisation's subscription status from the plugin's `subscription` table.
- **Removed:** the `tenant_links.stripe_*` columns, `ensureCustomer`, `checkoutUrl`, `checkoutReturn`, `activateFromSession`, `syncSubscription`, `handleStripeWebhook` and most of `stripe.ts`.
- `resyncSubscriptions` in the daily cron stays as a safety net, unless the plugin turns out to refetch from Stripe on webhooks already (to check).

### Connecting a tenant to Mattrax Cloud Services

See `TENANT_FLOWS.md` for the single "connect to Cloud Services" flow, which covers creating a tenant and linking one, on self-hosted and Cloud, plus server heartbeats and dashboard status.

### Email

Services keeps SES (the Worker's federated role) for its own email:
- Better Auth email codes and organisation invitations;
- vendor certificate renewal, link re-keyed and the operator's vendor key alerts;
- the Cloud device-limit email to an organisation's owners and admins, moved from the Rust server. It is triggered by the usage reports `cloud.ts` already receives;
- APNs certificate expiry emails to the organisation's owners and admins, from the server heartbeat (`TENANT_FLOWS.md` J6).

**Removed:**
- the tenant email API (`POST /tenants/me/email`, `sendEmail` in `tenant.ts`), per-tenant email caps, email reservations in `audit_events`, and the matching types in `crates/services-sdk`;
- the `login_code_sent` and `email_sent` events.

### What stays custom

Tenant links (`links.ts`, `link-store.ts`, `signed.ts`, `signing.ts`), APNs and vendor certificates (`apple.ts`, `vendor.ts`, `x509.ts`, `der.ts`), the Cloud platform API (`cloud.ts`, `platform.ts`), alerts, cron, the email templates, and `audit_events`. Audit events for sign-ins come from Better Auth `databaseHooks` on session creation.

### Removed (expected)

- `accounts.ts`: login codes, sessions, cookies, same-origin checks and IP prefixes.
- Most of `stripe.ts` and `billing.ts`.
- The `accounts`, `account_sessions` and `account_login_codes` tables and the Stripe columns on `tenant_links`.
- The matching tests in `services.test.ts` and `links.test.ts`. They are rewritten against Better Auth endpoints.
- `stripe.fake.ts`, if the plugin's tests can use Stripe's test mode or a fetch mock instead.

## Concepts (`AGENTS.md`)

- **Mattrax account** (renamed from Services account in `OIDC_PLAN.md`): "a person's identity on mattrax.app, signed in with a passkey or email code. Through Mattrax SSO it can sign in to any Mattrax server whose tenant lists it."
- **Organisation** *(new, needs approval)*: "a group of Mattrax accounts on mattrax.app, with owner, admin and member roles. It is one Stripe customer and owns tenant links. A tenant can give its members roles with an access entry on the organisation claim."
- **Tenant link:** owned by an organisation. Change "Billing is attached to the link" to "The link is billed to its organisation."

## Implementation order

1. Add the `Auth` Effect service, the D1 schema generated from `authOptions` as a new migration, and mount `/services/auth/*`.
2. Move sign-in to `emailOTP`, add passkeys, and update `routes/services/login.tsx` and `account.tsx` to use the Better Auth client. Remove `accounts.ts` and its tables.
3. Organisations: the plugin, a personal organisation on sign-up, invitations (email template and accept page), member management UI on the account page, tenant links owned by organisations, and `requireLinkAccess`.
4. Add the Stripe plugin with organisation customers, the per-organisation subscription and quantity sync, hosted links on organisations, and remove the custom Checkout and webhook code.
5. Mattrax SSO: `jwt`, `oauthProvider` and the `mattrax-server` client discovery, plus consent and login pages (verified link details), the organisation claim, and discovery at `https://mattrax.app/.well-known/openid-configuration`.
6. Rust server: the fixed SSO callback and administrator rules (`OIDC_PLAN.md`). `mttx services link` writes the organisation rule.
7. Update tests, `apps/landing/README.md`, `docs/self-hosting.md` and `AGENTS.md`.

## Open questions

None at the moment.
