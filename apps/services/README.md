# Mattrax services

Hosted services shared by Mattrax Cloud and self-hosted deployments.

Billing, licence checkout and the Stripe webhook run on a Cloudflare Worker
backed by D1. APNs delivery still runs on the legacy Node service until the
push queue moves into the main application binary; that entrypoint no longer
contains billing code.

| Endpoint                            | Runtime | Auth                                               | Purpose                                                            |
| ----------------------------------- | ------- | -------------------------------------------------- | ------------------------------------------------------------------ |
| `GET /`                             | Worker  | none                                               | Redirects people to `https://mattrax.app`.                         |
| `GET /health`                       | Worker  | none                                               | Liveness and feature flags.                                        |
| `GET /health/db`                    | Worker  | none                                               | D1 connectivity probe.                                             |
| `POST /api/platform/billing/*`      | Worker  | Deployment licence bearer                          | Self-hosted licence summary, portal, checkout, invoices and usage. |
| `POST /v1/billing/hosted/*`         | Worker  | `SERVICES_TOKEN` bearer                            | Hosted tenant billing, usage reports, renames and teardown.        |
| `POST /api/v1/billing/webhook`      | Worker  | Stripe signature                                   | Stripe subscription lifecycle for licences and hosted tenants.     |
| `POST /ingest/batch/`               | Worker  | none (opt-in, size-limited, rate-limited)          | Privacy-preserving PostHog batch proxy.                            |
| `POST /v1/apns/push` (also `/apns`) | Railway | `SERVICES_TOKEN` HMAC or deployment licence bearer | Relay a certificate-based MDM push to Apple.                       |

## Database (D1)

Billing has its own schema, prefixed `services_`, in the dedicated services D1
database:

- `services_deployment_license`
- `services_tenant`
- `services_subscription`
- `services_tenant_usage`
- `services_stripe_event`

It contains no foreign keys into the application database. The application
reports usage and caches the plan on its organisation row; the Stripe customer
and subscription live only here. Timestamps are Unix milliseconds and booleans
are `0`/`1` integers.

The schema lives in `packages/enterprise-billing/src/schema.ts`. Generate a
migration after changing it, then apply it at deploy time (CI does the same
before uploading the Worker):

```bash
pnpm --filter @mattrax/services db:generate
MATTRAX_SERVICES_D1_ID=<database-uuid> pnpm --filter @mattrax/services db:migrate
```

Migrations are **not** applied at Worker startup. The pre-D1 MySQL migrations
are kept under `apps/services/migrations-mysql` for the legacy relay and the
historical cutover only.

## Configuration

Worker secrets (never in source):

- `STRIPE_SECRET_KEY` — Stripe API key.
- `STRIPE_WEBHOOK_SECRET` — endpoint secret for `/api/v1/billing/webhook`.
- `STRIPE_DEVICE_MONTHLY_PRICE_ID` — hosted tenant device price.
- `STRIPE_LICENSE_PRICE_ID` — optional price for self-hosted licence checkout.
- `SERVICES_TOKEN` — shared machine-to-machine token used by the application
  for hosted billing and as the APNs relay HMAC key on the legacy service.
- `MATTRAX_CLOUD_URL` — application origin that receives entitlement updates.
- `MATTRAX_PLAN_LIMITS` — the same plan catalogue the application enforces.
- `POSTHOG_KEY` — optional PostHog project key for Worker-side analytics.
- `POSTHOG_ENVIRONMENT` — optional environment tag.

Text bindings:

- `POSTHOG_HOST` — PostHog ingestion host for Worker analytics.
- `POSTHOG_PROXY_ENABLED` — `true` to enable `/ingest/batch/`.
- `POSTHOG_UPSTREAM_HOST` — PostHog origin the proxy forwards to (must be
  HTTPS; defaults to `https://us.i.posthog.com`).
- `MATTRAX_RELEASE` — release label for analytics.

The D1 database is bound as `DB`. `MATTRAX_SERVICES_D1_ID` is read at deploy
time for migrations and the binding id; the Worker itself never sees the
Cloudflare API token.

## PostHog proxy

`POST /ingest/batch/` is an opt-in alternative to posting straight to PostHog.
It only forwards to PostHog's `/batch/` path, accepts at most 1 MB and 500
events, and strips every caller header (including `CF-Connecting-IP`, cookies
and referer). Each event's caller-supplied `$ip` is removed and
`$geoip_disable: true` is set, so PostHog never receives the installation's IP
or derives a location from it. Malformed bodies and wrong paths are rejected
without contacting PostHog. Without `POSTHOG_PROXY_ENABLED=true` the route
answers 404 and browsers/APIs continue to post directly to PostHog.

## Delivery order (APNs / Railway cutover)

1. Deploy the Worker and apply the D1 migration. The Worker takes billing and
   ingest routes on `services.mattrax.app`; the Railway relay keeps
   `/v1/apns/push`, `/apns` and `/health`.
2. Existing billing rows must be copied from the legacy MySQL
   `services_*` tables into D1 before traffic moves. The old
   `scripts/import-legacy-mysql.ts` remains a MySQL-to-MySQL utility for the
   historical cutover; a D1 import is a manual `cf d1 execute` step until the
   APNs workstream removes the Railway database. Keep
   `services_deployment_license` in the legacy MySQL database while the relay
   still validates self-hosted push licences.
3. Point Cloud's `MATTRAX_SERVICES_URL` at the Worker and rotate the Stripe
   webhook endpoint to the Worker URL.
4. Once the main binary owns push delivery, remove the Railway service and
   promote the Worker to a Custom Domain for the whole origin.

Routing both runtimes from one hostname relies on Cloudflare route specificity:
the Worker triggers only the billing, ingest and webhook paths, so the Railway
origin still receives APNs requests. Do not enable a Worker Custom Domain on
the services hostname until step 4.
