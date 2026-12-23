# Mattrax landing page

The marketing landing page and docs for Mattrax. The landing page is a Solid
Start v2 app (SolidJS 2, Vite Plus, Tailwind CSS v4) that is statically
prerendered; the docs are an Rspress site built from the repository-root
`docs/` directory and mounted at `/docs/`. Both are deployed together as a
Cloudflare Worker with static assets via `@cloudflare/vite-plugin`.

## Commands

Run from the repository root:

```sh
pnpm install
pnpm --filter @mattrax/landing dev      # landing + docs at http://localhost:9060
pnpm --filter @mattrax/landing build    # builds docs + landing and copies docs into Worker assets
pnpm --filter @mattrax/landing typecheck
pnpm --filter @mattrax/landing preview
```

The landing dev server starts the Rspress docs dev server on a free port and
proxies `/docs` to it, so `http://localhost:9060/docs/` serves the docs
beside the landing page and its root assets.

To deploy (uses the `cf` CLI's login; run `cf auth login` once):

```sh
pnpm --filter @mattrax/landing build
pnpm --filter @mattrax/landing exec cf deploy --prebuilt --dry-run   # validate
pnpm --filter @mattrax/landing exec cf deploy --prebuilt             # deploy
```

`pnpm --filter @mattrax/landing deploy` (`cf deploy`) builds and deploys in one step.

The Worker (`mattrax`) and its custom domain (`mattrax.app`) are
configured in `cloudflare.config.ts`. The build prerenders every route into
static HTML, so Cloudflare serves pages from its edge cache without invoking
the Worker. The Worker script runs only for the PostHog reverse proxy
(`/ph_4DkU/*`), the hosted services (`/services/*`) and requests that do not
match an asset. `vite build` writes
the Build Output to `.cloudflare/output`.

The build runs `rspress build` into `doc_build/`,
prerenders the landing routes, then `scripts/copy-docs.mjs` copies
`doc_build/` into the Worker's static assets as `docs/`. No extra Worker or
domain is needed: Cloudflare serves both the landing pages and `/docs/*` from
the edge cache.

`public/_headers` configures long-lived immutable caching for the hashed
`/assets/*` and `/docs/static/*` build output and shorter cache lifetimes for
public images, while HTML stays revalidated so a deployment takes effect
immediately. Static landing assets (logo, icons, manifest, OG image, 404 page)
are in `public/`; docs assets are in `docs/public/`.

## Analytics

PostHog web analytics, web vitals, surveys and error tracking initialize in the
browser from `src/lib/analytics.ts` using a hardcoded public write-only project
token. The SDK and those extensions are bundled from `posthog-js` (the
`no-external` build) into the hashed `/assets` chunks, so nothing is downloaded
from PostHog at runtime and Dependabot updates them with the rest of the
dependencies. Using another PostHog feature, such as session replay, needs its
extension imported there too. PostHog loads after the page's `load` event once
the browser is idle, so it never delays the largest contentful paint. The docs
under `/docs/` call the same `initAnalytics` from their theme's `Layout`
(`docs/.config/theme/components/Layout`), so they report to the same project
through the same proxy.

Requests go through the Worker's `/ph_4DkU/*` reverse proxy
(`src/lib/posthog-proxy.ts`, called from `src/middleware.ts`). Filter lists
block PostHog's endpoint paths (such as EasyPrivacy's `/i/v0/e/*`) on any
domain, so the SDK's `rewriteRequestPath` sends each canonical path as one
base64url segment (`/ph_4DkU/L2kvdjAvZS8` for `/i/v0/e/`) and the proxy
decodes it (`src/lib/posthog-path.ts`). The proxy forwards static/array
traffic to `us-assets.i.posthog.com` and everything else to
`us.i.posthog.com`. The same middleware handles the proxy in `vite dev`.

## Hosted services

The Worker also hosts Mattrax Services, the account, billing and certificate
service that Mattrax servers depend on. It is built in `src/services` and runs
on every `/services/*` request (`runWorkerFirst`), so it is never prerendered
or cached. `src/services/worker.ts` composes the handler and the daily cron,
and `src/entry.ts` wires the cron into the Solid Start handler.

### Accounts and organisations

- **Auth** (`src/services/auth.ts`, `auth-instance.ts`) is Better Auth, mounted
  at `/services/auth/*`. It signs people in with an 8-digit emailed code (valid
  5 minutes, 3 attempts, with a per-address limit) or a passkey. Sign-in is at
  `/services/login` and returns to a `/services/` page only.
- Every new user gets a personal organisation. An organisation has owners,
  admins and members, who are invited by email. An organisation cannot be
  deleted while it has active tenant links.
- Mattrax SSO (`sso.ts`) is an OIDC provider with issuer `https://mattrax.app`
  and ES256 tokens. Its discovery document is at
  `/.well-known/openid-configuration`, consent is at `/services/consent`, and
  the `https://mattrax.app/orgs` claim lists each member's organisation roles.
  Token and userinfo IP limits are off, since Mattrax Cloud refreshes from a
  few egress addresses.
- Rate limits are Cloudflare bindings. `AUTH_STRICT` covers codes and passkeys,
  `AUTH_LIMIT` covers the rest of Better Auth, and a limiter error fails closed.

### Pages

Under `src/routes/services`:

- `/services` opens the active organisation's page, or redirects to the one the person belongs to.
- `/services/account` manages the person's profile, passkeys, sessions and theme.
- `/services/link` approves a server's link request. Its query carries the
  server origin, tenant ID and name, the key's SHA-256, the requester and an
  opaque state. `/services/link/finish?approval=<id>` is Stripe Checkout's
  return page.
- `/services/invitations/:id` accepts an organisation invitation.
- `/services/o/:org` has `servers`, `servers/:link`, `members`, `billing` and
  `settings`. Owners and admins can revoke self-hosted links from the server page.
- `/services/vendor` is the operator's Apple vendor certificate renewal page.

### Tenant links

A tenant link connects a Mattrax server (`src/services/links.ts`,
`link-store.ts`) to its organisation. Links are unique by public key.

1. The server's admin opens `/services/link` from the server. An owner or admin
   of the organisation, signed in, starts a request through
   `POST /services/api/v1/link-approvals`. The response is either a
   `redirect` (the organisation already has a live subscription) or a
   `checkout_url` for self-hosted links without one.
2. After Checkout, `POST /services/api/v1/link-approvals/:id/finish` issues a
   one-time code and redirects to `{origin}/services/link/callback?code=&state=`.
3. The server calls `POST /services/api/v1/tenant-links/complete` with the code,
   its raw ML-DSA-65 public key, its origin and its tenant ID. It must be signed
   by that key. The server checks `sha256(public_key)` against the approval, the
   origin and tenant match, and a retry of the same request returns the same
   link. For platform origins (`PLATFORM_KEYS`), the request also needs an
   attestation over `MATTRAX-PLATFORM-ATTEST-V1`, the code, the origin, the
   tenant ID and the public key, one per line (`attestation.ts`).
4. The server then calls `POST /services/api/v1/tenant-links/me/heartbeat`
   (version, active devices, APNs expiry, warnings). The response is
   `billing_status`: `free`, `active`, `none` or `lapsed`, and a `billing_url`
   when billing needs attention. A heartbeat never calls Stripe and always
   succeeds for an active link.
5. `POST /services/api/v1/tenant-links/me/apns/sign` signs Apple push CSRs
   synchronously, capped at 50 signings per link per day (audit event
   `apns_signed`). A lapsed self-hosted link gets `402 payment_required` with a
   `billing_url`. Hosted links are never refused.
6. `DELETE /services/api/v1/tenant-links/me` revokes the calling link. It is
   idempotent. Every revocation goes through `setLinkStatus`, which also syncs
   the self-hosted subscription quantity.

Server requests are signed (`src/services/signing.ts` builds the canonical
string and `signed.ts` verifies it). `crates/services-sdk/tests/fixtures/request_signature.json`
holds the vectors the Rust signer must match.

### Billing

Billing mirrors Stripe through Better Auth's Stripe plugin (`billing.ts`,
`stripe.ts`). Two plans are configured, both with a 30-day free trial per
organisation:

- `services-self-hosted`: the $10 per tenant per month licensed price
  (lookup key `mattrax_self_hosted_monthly`). Its quantity is kept equal to the number of
  active self-hosted links, on a best-effort basis; the daily cron repairs drift.
- `services`: hosted Mattrax Cloud devices, on the flat $3 per unit metered
  price (lookup key `mattrax_cloud_device_monthly`). Usage goes to the
  `mattrax_cloud_active_devices` meter with identifier `{org}:{date}`. The
  billable quantity is, per hosted tenant, the maximum of zero and its active
  devices minus 5, over a 35-day window.

The Worker finds both price IDs at runtime by their lookup keys, once per
isolate, with its own `STRIPE_API_KEY` (`stripePriceIds` in `stripe.ts`), so
the build needs no price IDs. It recognises a subscription's self-hosted item
by the price's product, so items still on a retired price are updated rather
than duplicated.

Stripe webhooks arrive at `/services/auth/stripe/webhook`. The plugin keeps
the `subscription` rows in D1 up to date from them. Webhook bodies can arrive
late or out of order, so the daily cron also sets each row's status from
Stripe.

### Cron

`cron.ts` runs daily at 08:17 UTC. It renews the vendor certificate when it is
within 30 days of expiry and emails the operator a renewal link, checks
CloudTrail for unexpected vendor key activity (`alerts.ts`), re-syncs every
subscription, reports hosted device meters, sends device-limit notices and APNs
expiry notices (30 and 7 days before), revokes self-hosted links that have not
sent a heartbeat for 72 hours, and deletes expired approvals and vendor upload
tokens, and audit events older than 730 days.

### Vendor certificate

The Apple MDM vendor key lives in AWS KMS and is used through the `AWS`
federated credential. `vendor.ts` builds the CSR and serves it at
`/services/vendor/csr`. `POST /services/vendor/certificate` takes the certificate
Apple issues, using a 3-day upload token in the renewal email's URL fragment.
`GET /services/api/v1/health` returns 503 when there is no live certificate or
it expires within 7 days, so uptime monitoring catches a missed renewal.

### API and OpenAPI

The API is built with Effect's `HttpApi` under `/services/api/v1`
(`api.ts`, `server.ts`). The OpenAPI document is `/services/api/v1/openapi.json`,
and `/services/api/docs` renders it with Scalar, loaded from jsDelivr with a
pinned version and SRI hash. `crates/services-sdk` is the Rust client generated
from that document; see `crates/services-sdk/README.md`.

### Bindings, secrets and configuration

Bindings are declared in `cloudflare.config.ts`:

- `DB`: the D1 database. Its schema is `migrations/0001_init.sql`, which holds
  the Better Auth tables, `tenant_links`, `link_approvals`, `audit_events` and
  the vendor certificate tables.
- `AWS` and `VENDOR_KEY_ARN`: the KMS vendor key, signed outside the Worker
  (set up in `infra/`, see `infra/README.md`).
- `PUBLIC_URL`: the site origin.
- `PLATFORM_KEYS`: a JSON map keyed by platform origin, each holding a `keyId`
  and a standard base64 raw ML-DSA-65 public key. The Cloud server holds the
  private half.
- `BURST_LIMIT`, `AUTH_STRICT` and `AUTH_LIMIT`: rate limiters.

Secrets are set as Worker secrets, or in `.dev.vars` for development:

- `BETTER_AUTH_SECRET`: signs sessions, OAuth codes and state. Generate it with
  `openssl rand -base64 32`.
- `STRIPE_API_KEY`: the runtime restricted key. It needs Customers, Checkout
  Sessions, Subscriptions, Billing Meter Events and Customer Portal write, and
  Prices read.
- `STRIPE_WEBHOOK_SECRET`: the webhook signing secret.

The sender address, operator address and Apple Team ID are constants in
`src/services/constants.ts`. All outgoing email goes through `sendEmail` in
`src/services/platform.ts`, which calls SES v2 with the AWS binding.

### Stripe setup in CI

`scripts/stripe-sync.mjs` runs in the deploy workflow with the GitHub Actions
secret `STRIPE_API_KEY`, a setup restricted key that needs Products, Prices,
Billing Meters and Webhook Endpoints write access. It runs in two modes:

- `price` ensures the self-hosted product and $10 per month price, the Cloud
  device product, the `mattrax_cloud_active_devices` meter and the flat $3
  metered price, each with its lookup key. When a price changes, it creates the
  new price with `transfer_lookup_key`, so a lookup never finds none, then
  archives the old one. The deploy that follows restarts the Worker, which then
  resolves the new ID.
- `webhook` ensures the endpoint at `https://mattrax.app/services/auth/stripe/webhook`
  exists, subscribed to `checkout.session.completed` and
  `customer.subscription.created`, `customer.subscription.updated` and
  `customer.subscription.deleted`. When it creates the endpoint, the deploy
  workflow stores the signing secret on the Worker. An endpoint at an old URL is
  not changed; delete any left at `/services/api/v1/stripe/webhook` in the Stripe
  dashboard.

Checkout accepts promotion codes created in the Stripe Dashboard.

### Development and tests

Development signs with a throwaway in-memory vendor key, since federated
credentials only work in the deployed Worker. Apply the migration locally and
run the tests:

```sh
pnpm --filter @mattrax/landing exec cf d1 migrations apply <database-id> --local
pnpm --filter @mattrax/landing test
pnpm --filter @mattrax/landing test:tear
```

The tests run against a migrated in-memory SQLite database (`test-d1.ts`) and
drive the real Effect programs and HTTP routes: the link flow, signature and
origin gates, attestation, and the OpenAPI paths. Rules that hold for every
input are property tests (`fast-check`).

The Services model test (`test/services-world.ts`) runs the whole Worker app
(`app.ts`) with the trial's clock and randomness, Stripe stood in at its HTTP
boundary (`test/fake-stripe.ts`) and SES at its `fetch`. Seeded sequences of
approvals, Checkouts, completions, heartbeats, webhooks out of order, Stripe
outages, price changes and daily crons check drafts, links, billing, metering
and notices after every step. `test` runs it with `fast-check`; `test:tear`
runs the same world under `tear`. Shrunk failures are kept as named steps in
`test/services.regressions.test.ts`.

Apply migrations to production before deploying code that needs them:
`pnpm --filter @mattrax/landing exec cf d1 migrations apply <database-id>`.
## Links

Every destination used on the landing page lives in `src/lib/links.ts`
(`GET_STARTED_URL`, `GITHUB_URL`, `DISCORD_URL`, `DOCS_URL`, `AUTHOR_URL`, `BRAND_URL`,
plus the `LEGAL_URL` hub and its `SECURITY_URL`, `PRIVACY_URL` and
`TERMS_URL` routes under `/legal/*`). Change `GET_STARTED_URL` there to
update every "Get Started" button.

## Structure

- `src/routes/index.tsx` — landing page shell, metadata and section order.
- `src/routes/brand.tsx` — brand page with downloads of the wordmark and app
  icon from `public/`, plus colours, typefaces and usage rules. Right-clicking
  or long-pressing the nav wordmark opens a menu to copy the wordmark or icon, download every
  asset as a zip (`src/lib/brand.ts`, built in the browser by `src/lib/zip.ts`)
  or open the brand page.
- `src/routes/legal/index.tsx` — legal hub listing the policies.
- `src/routes/legal/privacy.tsx`, `terms.tsx`, `security.tsx` — legal and
  security pages under `/legal/*`, sharing `src/components/legal-page.tsx`.
- `public/_redirects` — redirects legacy `/privacy`, `/terms` and `/security`
  URLs to `/legal/*` at the edge.
- `src/middleware.ts` — handles the PostHog reverse proxy and hosted services.
- `src/components/` — nav, hero + live console, platform strip, bento tiles, CTA
  and footer.
- `src/styles/app.css` — Tailwind theme tokens, shared keyframes and the
  scroll-driven reveal/watermark animations. Component styles are Tailwind
  utilities in the components themselves.
- `src/lib/motion.ts` — reduced-motion, visibility and scripted-sequence helpers.
- `src/lib/analytics.ts` — PostHog initialization.
- `src/lib/posthog-path.ts`, `src/lib/posthog-proxy.ts`, `src/middleware.ts` — PostHog reverse proxy.
- `public/.well-known/security.txt` — RFC 9116 security contact and policy.
- `scripts/copy-docs.mjs` — copies `doc_build/` into the Worker's static assets.
- `docs/` — Rspress content, theme config and public assets for `/docs/`.
