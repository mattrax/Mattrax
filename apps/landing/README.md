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

The Worker also hosts Mattrax Services: the API under `/services/api`
(`src/services`, built with Effect's `HttpApi`) and its pages under
`/services` (`src/routes/services`). Both run in the Worker on every request
(`runWorkerFirst`) and are never prerendered or cached. `src/entry.ts` wraps
the Solid Start handler to add the daily cron.

- `/services/api/v1/health` returns 503 when there is no live Apple MDM vendor
  certificate or it expires within 7 days, so uptime monitoring catches a
  missed renewal.
- `/services/vendor` is the operator's renewal page. The daily cron
  (`src/services/vendor.ts`) builds a CSR from the vendor key in AWS KMS and
  emails `OPERATOR_EMAIL` a link to it, with a 3-day upload token in the URL
  fragment, until the certificate Apple issues is uploaded through
  `POST /services/vendor/certificate`. `GET /services/vendor/csr` serves the
  pending CSR.
- `/services/login` and `/services/account` are for Services accounts
  (`src/services/accounts.ts`): sign-in by an 8-digit emailed code, then a
  30-day session cookie. Login code caps and wrong-attempt limits are counted
  in D1. Every browser POST must carry an `Origin` equal to `PUBLIC_URL`.
- Tenant links (`src/services/links.ts`, `link-store.ts`) connect a
  self-hosted tenant to Services. A server creates a pending link with
  `POST /services/api/v1/tenant-links`, signed by the link's new ML-DSA-65
  key; an admin approves it with its user code on `/services/authorize/<id>`
  and goes through Stripe Checkout, which activates it. Owners manage tenants
  on `/services/account/tenants/<id>`: billing portal, resubscribing,
  re-key codes and revocation.
- Hosted Mattrax Cloud tenants use `/services/api/v1/internal/cloud/*`
  (`src/services/cloud.ts`), signed by a Cloud platform key from
  `PLATFORM_KEYS`. The Cloud platform creates active hosted links, starts
  Checkout and Customer Portal sessions for them (returning to the tenant's
  server origin rather than mattrax.app), re-keys them, and reports active
  device counts to Stripe's `mattrax_cloud_active_devices` meter for the
  graduated price (first 5 free, $3 per device per month). Hosted links always
  stay usable on the free tier.
- Server requests are signed (`src/services/signing.ts` builds the canonical
  string, `signed.ts` verifies it). `crates/services-sdk/tests/fixtures/request_signature.json`
  holds test vectors that the Rust signer must match.
- The signed tenant API (`src/services/tenant.ts`) signs APNs CSRs and sends
  templated email (`templates.ts`, including `cloud_device_limit`). Both are
  idempotent by request ID and capped per tenant through audit event
  reservations.
- Billing (`src/services/billing.ts`, `stripe.ts`) mirrors Stripe. Every
  stored status is fetched from Stripe; the webhook at
  `/services/api/v1/stripe/webhook` only says what to fetch, and
  `/services/checkout/return` is Checkout's success URL. Cloud usage is
  reported through Stripe's billing meter events API.
- The daily cron (`src/services/cron.ts`) also polls CloudTrail for
  unexpected signers or changes to the vendor key (`src/services/alerts.ts`),
  re-syncs every subscription and deletes expired sessions, old login codes and
  audit events, pending links a day after they expire and expired re-key
  codes.
- `/services/api/openapi.json` is the OpenAPI document and
  `/services/api/docs` renders it with Scalar, loaded from jsDelivr with a
  pinned version and SRI hash.
- `crates/services-sdk` is the Rust client, generated from the OpenAPI
  document. `pnpm --filter @mattrax/landing test` fails when the committed
  copy is stale; see `crates/services-sdk/README.md`.

Bindings are declared in `cloudflare.config.ts`: the `DB` D1 database (schema
in `migrations/`), the `AWS` federated credential and `VENDOR_KEY_ARN` used
for the KMS vendor key, SES email and CloudTrail polling (set up in
`infra/`, see `infra/README.md`), `STRIPE_PRICE_SELF_HOSTED`,
`STRIPE_PRICE_CLOUD_DEVICE`, `PLATFORM_KEYS` (a text JSON map of key ID to
standard base64 raw ML-DSA-65 platform public key) and the `BURST_LIMIT`
rate limiter. The sender address, operator address and Apple
Team ID are non-secret constants in `src/services/constants.ts`. `PLATFORM_KEYS`
is a JSON map of Cloud platform public keys, committed in
`cloudflare.config.ts` next to the other non-secret constants. All outgoing
email goes through `sendEmail` in `src/services/platform.ts`, which calls the
SES v2 API with the AWS binding. The Worker's secrets are `STRIPE_API_KEY` (a
restricted runtime key: Customers, Checkout Sessions, Subscriptions,
Billing Meter Events and Customer Portal write) and `STRIPE_WEBHOOK_SECRET`.
Set the runtime key directly as a Cloudflare Worker secret; set both in
`.dev.vars` for development. In CI, `scripts/stripe-sync.mjs` uses the GitHub
Actions secret `STRIPE_API_KEY`, which holds the setup restricted key
(Products, Prices, Billing Meters, Meter Events and Webhook Endpoints write),
to ensure the self-hosted product and $10/month price, the Cloud product,
`mattrax_cloud_active_devices` Billing Meter and graduated metered price
(first 5 free, then $3/device/month), and production webhook exist, and passes
both price IDs into the build. When it creates the webhook, the deploy workflow
stores its signing secret on the Worker. Checkout accepts promotion codes
created in the Stripe Dashboard for testing. Federated
credentials only work in the deployed Worker, so development signs with a
throwaway in-memory key. Apply the migrations locally and run the tests:

```sh
pnpm --filter @mattrax/landing exec cf d1 migrations apply <database-id> --local
pnpm --filter @mattrax/landing test
```

Apply new migrations to production before deploying code that needs them:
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
