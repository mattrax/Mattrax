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
browser from `src/analytics/analytics.ts` using a hardcoded public write-only project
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
(`src/analytics/posthog-proxy.ts`, called from `src/middleware.ts`). Filter lists
block PostHog's endpoint paths (such as EasyPrivacy's `/i/v0/e/*`) on any
domain, so the SDK's `rewriteRequestPath` sends each canonical path as one
base64url segment (`/ph_4DkU/L2kvdjAvZS8` for `/i/v0/e/`) and the proxy
decodes it (`src/analytics/posthog-path.ts`). The proxy forwards static/array
traffic to `us-assets.i.posthog.com` and everything else to
`us.i.posthog.com`. The same middleware handles the proxy in `vite dev`.

## Hosted services

The Worker also hosts Mattrax Services, the account, billing and certificate
service that Mattrax servers depend on. It is built in `src/services` and runs
on every `/services/*` request (`runWorkerFirst`), so it is never prerendered
or cached. `src/services/edge/worker.ts` composes the handler and the daily cron,
and `src/entry.ts` wires the cron into the Solid Start handler.

### Accounts

- **Auth** (`src/services/auth/auth.ts`, `auth-instance.ts`) is Better Auth, mounted
  at `/services/auth/*`. It signs people in with an 8-digit emailed code (valid
  5 minutes, 3 attempts, with a per-address limit) or a passkey. Sign-in is at
  `/services/login` and returns to a `/services/` page only.
- Mattrax SSO (`sso.ts`) is an OIDC provider with issuer `https://mattrax.app`
  and ES256 tokens. Its discovery document is at
  `/.well-known/openid-configuration` and consent is at `/services/consent`.
  Token and userinfo IP limits are off, since Mattrax Cloud refreshes from a
  few egress addresses.
- Rate limits are Cloudflare bindings. `AUTH_STRICT` covers codes and passkeys,
  `AUTH_LIMIT` covers the rest of Better Auth, and a limiter error fails closed.

### Pages

Under `src/routes/services`:

- `/services` lists the servers the account signed in to, each with its
  connection state and the tenants it reports the account has access to right
  now. Offline servers are listed without tenants.
- `/services/t/:server/:tenant` shows one tenant, and its billing when the
  tenant is hosted and the account has `billing:manage`.
- `/services/account` manages the person's profile, passkeys, sessions and theme.
- `/services/vendor` is the operator's Apple vendor certificate renewal page.

### Server connection

Each Mattrax server keeps one WebSocket to `/services/connect`. The upgrade
carries the server's ML-DSA-65 public key, a timestamp, a nonce and a signature
over them and Cloud Services' origin (`x-mattrax-key`, `x-mattrax-timestamp`,
`x-mattrax-nonce`, `x-mattrax-signature`; `signing.ts`). The Worker routes it
to that key's `ServerConnection` Durable Object (`server-connection.ts`, logic in
`connection.ts`), which accepts only a verified upgrade within 5 minutes whose
nonce it hasn't seen. Requests go to the socket that opened or pinged last, as
JSON frames correlated by ID with a 10-second timeout (`protocol.ts`); a socket
silent for 75 seconds is closed when found. The shapes are the fixtures in
`crates/server/services-sdk/fixtures/`, which `protocol.test.ts` parses and produces
exactly.

Prerendering imports the built Worker in Node, which has no
`cloudflare:workers`, so `vite.config.ts` registers
`scripts/cloudflare-workers-hooks.mjs` to resolve it to a stand-in. Pages never
use it; the Durable Object only runs on Workers.

The server sends `hello` (origin and version; the reply says whether the key is
hosted and gives its Mattrax SSO client secret), `usage` (a tenant's active devices; the reply is its device
allowance), `purged` (a tenant it purged) and `apns_sign` (20 per key per day).
Cloud Services sends `access` (`server-messages.ts`, `connections.ts`).

### Dashboard routing

Cloud Services never evaluates or caches `tenant.access`, and identifies servers
only by server key, never by origin. Every server key is an OIDC client
discovered on first use (`sso.ts`, stored in `oauthClient` for foreign keys):
its client ID is the key ID, its secret is an HMAC of `BETTER_AUTH_SECRET` and
the key ID, handed to the server in `hello` and checked with
`client_secret_basic`, and its only redirect URI is under the origin the key's
live connection announced (none while it is offline). Whenever Cloud Services
issues a Mattrax SSO ID token (audience: the key ID) to an authenticated key,
through the OIDC token endpoint or `POST /services/api/id-token` (for `mttx`,
DPoP-bound), it records `(account, server_key)` in `account_servers`
(`tenants.ts`, `tenant-store.ts`).

`GET /services/api/me/tenants` asks each of the account's keys over its own
connection, sending `access` with the account's subject, email,
`email_verified` and name, 3 seconds each. The origin the key announced is
shown only as a label, with a short key fingerprint. A key that isn't connected,
times out or errs is listed offline; one that answers with no tenants loses its
route. Routes unused for 90 days are deleted.

Tenant grants (`POST /services/api/tenant-grants`, and the browser flow at
`/services/tenant-grant`) go to any account with a verified email, for any
connected server key, with that key as audience (`aud`); the reply carries the
key's announced origin for the redirect. The server decides whether it accepts them
(`MATTRAX_TENANT_CREATORS`).

### Billing

Stripe is the only billing record (`billing.ts`, `stripe.ts`). Each hosted
tenant is its own Stripe customer, found by metadata `server_key` and
`tenant_id` and created on its first Checkout; no account is ever a Stripe
customer. A live subscription is `active`, `trialing` or `past_due`.

`usage` from a hosted server answers the tenant's allowance:
`{allowed_devices, free_devices, valid_until}`. Without a live subscription it
allows `FREE_DEVICES` devices for an hour; with one, `allowed_devices` is `null`
until the subscription's current period ends, and the active devices above
`FREE_DEVICES` go to the `mattrax_cloud_active_devices` meter on the flat $3 per
unit price (lookup key `mattrax_cloud_device_monthly`). The server stores and
enforces the allowance. Self-hosted servers get `{}`. A Stripe failure answers
an error, and the server keeps what it has.

`POST /services/api/tenants/:server/:tenant/billing` returns a Checkout session
(no live subscription; a 30-day trial on the tenant's first) or a billing portal
session (live subscription), for hosted tenants only. Before any Stripe call,
Cloud Services sends `access` to the server and requires `billing:manage` on
that tenant in the answer; it refuses with 503 when the server is not connected,
times out or errs. A `purged` message cancels the tenant's subscriptions.

The Worker finds the price ID at runtime by its lookup key, once per isolate,
with its own `STRIPE_API_KEY` (`stripePriceIds` in `stripe.ts`), so the build
needs no price IDs.

### Cron

`cron.ts` runs daily at 08:17 UTC. It renews the vendor certificate when it is
within 30 days of expiry and emails the operator a renewal link, checks
CloudTrail for unexpected vendor key activity (`alerts.ts`), deletes routes and
announcements unused for 90 days, and deletes expired vendor upload tokens.

### Vendor certificate

The Apple MDM vendor key lives in AWS KMS and is used through the `AWS`
federated credential. `vendor.ts` builds the CSR and serves it at
`/services/vendor/csr`. `POST /services/vendor/certificate` takes the certificate
Apple issues, using a 3-day upload token in the renewal email's URL fragment.
`GET /services/api/v1/health` returns 503 when there is no live certificate or
it expires within 7 days, so uptime monitoring catches a missed renewal.

### API

The routes are plain Effect `HttpRouter` routes under `/services/api`
(`server.ts`, errors in `api.ts`). `GET /services/api/v1/health` answers
`{"ok": true}`.

### Bindings, secrets and configuration

Bindings are declared in `cloudflare.config.ts`:

- `DB`: the D1 database, which enforces foreign keys. Its schema is
  `migrations/0001_init.sql`: the Better Auth tables, `account_servers` and
  the vendor certificate tables.
- `ServerConnection`: the Durable Object, one per server key.
- `AWS` and `VENDOR_KEY_ARN`: the KMS vendor key, signed outside the Worker
  (set up in `infra/`, see `infra/README.md`).
- `PUBLIC_URL`: the site origin.
- `HOSTED_SERVER_KEYS`: a JSON array of the key IDs of the servers Mattrax
  hosts. Their tenants are billed and limited.
- `FREE_DEVICES`: the devices a hosted tenant without a subscription may have.
- `BURST_LIMIT`, `AUTH_STRICT` and `AUTH_LIMIT`: rate limiters.

Secrets are set as Worker secrets, or in `.dev.vars` for development:

- `BETTER_AUTH_SECRET`: signs sessions, OAuth codes and state. Generate it with
  `openssl rand -base64 32`.
- `STRIPE_API_KEY`: the runtime restricted key. It needs Customers, Checkout
  Sessions, Subscriptions, Billing Meter Events and Customer Portal write, and
  Prices read.

The sender address, operator address and Apple Team ID are constants in
`src/services/base/constants.ts`. All outgoing email goes through `sendEmail` in
`src/services/platform/platform.ts`, which calls SES v2 with the AWS binding.

### Stripe setup in CI

`scripts/stripe-sync.mjs price` runs in the deploy workflow with the GitHub
Actions secret `STRIPE_API_KEY`, a setup restricted key that needs Products,
Prices and Billing Meters write access. It ensures the Cloud device product, the
`mattrax_cloud_active_devices` meter and the flat $3 metered price with its
lookup key. When a price changes, it creates the new price with
`transfer_lookup_key`, so a lookup never finds none, then archives the old one.
The deploy that follows restarts the Worker, which then resolves the new ID.
Cloud Services takes no Stripe webhooks; it reads Stripe live.

Checkout accepts promotion codes created in the Stripe Dashboard.

### Development and tests

Development signs with a throwaway in-memory vendor key, since federated
credentials only work in the deployed Worker. Apply the migration locally and
run the tests:

```sh
pnpm --filter @mattrax/landing exec cf d1 migrations apply <database-id> --local
pnpm --filter @mattrax/landing test
```

The tests run against a migrated in-memory SQLite database with foreign keys on,
as D1 has them (`test-d1.ts`), and drive the real Effect programs and HTTP
routes: the signed upgrade and correlation, the wire fixtures, route recording,
the `/me/tenants` fan-out, grants and billing against a Stripe stand-in at its
HTTP boundary. Rules that hold for every input are property tests
(`fast-check`). The server side of the protocol is checked by the system model
in `crates/testing/sim`.

Apply migrations to production before deploying code that needs them:
`pnpm --filter @mattrax/landing exec cf d1 migrations apply <database-id>`.

## Links

Every destination used on the landing page lives in `src/site/links.ts`
(`GET_STARTED_URL`, `GITHUB_URL`, `DISCORD_URL`, `DOCS_URL`, `AUTHOR_URL`, `BRAND_URL`,
plus the `LEGAL_URL` hub and its `SECURITY_URL`, `PRIVACY_URL` and
`TERMS_URL` routes under `/legal/*`). Change `GET_STARTED_URL` there to
update every "Get Started" button.

## Structure

- `src/routes/index.tsx` — landing page shell, metadata and section order.
- `src/routes/brand.tsx` — brand page with downloads of the wordmark and app
  icon from `public/`, plus colours, typefaces and usage rules. Right-clicking
  or long-pressing the nav wordmark opens a menu to copy the wordmark or icon, download every
  asset as a zip (`src/brand/brand.ts`, built in the browser by `src/brand/zip.ts`)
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
- `src/motion/motion.ts` — reduced-motion, visibility and scripted-sequence helpers.
- `src/analytics/analytics.ts` — PostHog initialization.
- `src/analytics/posthog-path.ts`, `src/analytics/posthog-proxy.ts`, `src/middleware.ts` — PostHog reverse proxy.
- `public/.well-known/security.txt` — RFC 9116 security contact and policy.
- `scripts/copy-docs.mjs` — copies `doc_build/` into the Worker's static assets.
- `docs/` — Rspress content, theme config and public assets for `/docs/`.
