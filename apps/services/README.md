# Mattrax services

Hosted services shared by Mattrax Cloud and self-hosted deployments.

Billing, licence checkout, vendor-signed APNs identities and the Stripe
webhook run on a Cloudflare Worker backed by D1. APNs delivery still runs on
the legacy Node service until the push queue moves into the main application
binary; that entrypoint no longer contains billing code.

| Endpoint                             | Runtime | Auth                                               | Purpose                                                              |
| ------------------------------------ | ------- | -------------------------------------------------- | -------------------------------------------------------------------- |
| `GET /`                              | Worker  | none                                               | Redirects people to `https://mattrax.app`.                           |
| `GET /health`                        | Worker  | none                                               | Liveness and feature flags.                                          |
| `GET /health/db`                     | Worker  | none                                               | D1 connectivity probe.                                               |
| `POST /api/platform/billing/*`       | Worker  | Deployment licence bearer                          | Self-hosted licence summary, portal, checkout, invoices and usage.   |
| `POST /v1/billing/hosted/*`          | Worker  | `SERVICES_TOKEN` bearer                            | Hosted tenant billing, usage reports, renames and teardown.          |
| `POST /v1/apns/identity/status`      | Worker  | Deployment licence bearer + bound origin           | Subscription/approval/vendor state for self-hosted APNs identity.    |
| `POST /v1/apns/identity/csr`         | Worker  | Deployment licence bearer + bound origin           | Vendor-sign a public CSR as an Apple plist. Never returns a key.     |
| `POST /api/v1/billing/webhook`       | Worker  | Stripe signature                                   | Stripe subscription lifecycle for licences and hosted tenants.       |
| `POST /ingest/batch/`                | Worker  | none (opt-in, size-limited, rate-limited)          | Privacy-preserving PostHog batch proxy.                              |
| `POST /v1/apns/push` (also `/apns`)  | Railway | `SERVICES_TOKEN` HMAC or deployment licence bearer | Relay a certificate-based MDM push to Apple.                         |

## Database (D1)

Billing has its own schema, prefixed `services_`, in the dedicated services D1
database:

- `services_deployment_license`
- `services_tenant`
- `services_subscription`
- `services_tenant_usage`
- `services_stripe_event`
- `services_apns_identity_approval`
- `services_apns_identity_request`
- `services_apns_identity_rate_limit`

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

The command uses `cf d1 migrations apply <id> --dir ./migrations --pattern
'./migrations/*/migration.sql'`; Drizzle's nested layout does not match the
default `<dir>/*.sql` glob. For local Worker development set
`MATTRAX_SERVICES_D1_ID` to any valid UUID (for example
`11111111-1111-4111-8111-111111111111`) and use `db:migrate:local`; Miniflare
keeps that database under `.cloudflare/state`. Migrations are **not** applied at Worker startup.
The pre-D1 MySQL migrations are kept under `apps/services/migrations-mysql` for
the legacy relay and the historical cutover only.

## Configuration

Worker secrets (never in source):

- `STRIPE_SECRET_KEY` — Stripe API key.
- `STRIPE_WEBHOOK_SECRET` — endpoint secret for `/api/v1/billing/webhook`.
- `STRIPE_DEVICE_MONTHLY_PRICE_ID` — hosted tenant device price.
- `STRIPE_LICENSE_PRICE_ID` — optional price for self-hosted licence checkout.
- `SERVICES_TOKEN` — shared machine-to-machine token used by the application
  for hosted billing and as the APNs relay HMAC key on the legacy service.
- `MATTRAX_CLOUD_URL` — application origin that receives entitlement updates.
  Must be `https:`; each push carries `SERVICES_TOKEN`. For a local loopback
  development origin only, set `MATTRAX_ALLOW_INSECURE_CLOUD_URL=true` to
  permit `http://localhost`. Never enable that flag on a hosted deployment.
- `MATTRAX_PLAN_LIMITS` — the same plan catalogue the application enforces.
- `POSTHOG_KEY` — optional PostHog project key for Worker-side analytics and
  the ingestion proxy. The proxy rejects any other project key.
- `POSTHOG_ENVIRONMENT` — optional environment tag.
- `CLOUD_APPLE_VENDOR_CERT` — Apple MDM vendor certificate for self-hosted
  APNs CSR signing. PEM; exactly one CERTIFICATE block, no private key. The validator accepts every Apple
  Worldwide Developer Relations intermediate currently published (G2–G6) and
  returns the matching chain to Apple.
- `CLOUD_APPLE_VENDOR_KEY` — matching unencrypted PKCS#8 RSA private key.
  Only sign/verify nonces and CSRs; it is never returned or logged.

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
without contacting PostHog. `POST /ingest/batch/` accepts CORS preflight so a
browser can use it; set `POSTHOG_PROXY_URL=https://services.mattrax.app/ingest`
on the dashboard Worker to opt in. Without `POSTHOG_PROXY_ENABLED=true` the
route answers 404 and browsers/APIs continue to post directly to PostHog.

## Vendor APNs identities

Self-hosted deployments keep the APNs private key locally and send only a
public CSR to `POST /v1/apns/identity/csr`. The route requires an active
licence subscription, a manually approved `services_apns_identity_approval`
row and a valid vendor certificate/key pair. The response is the Apple plist;
the vendor private key and tenant private key are never returned.

Approve or revoke a deployment licence with:

```bash
CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
  pnpm --filter @mattrax/services apns:identity approve \
    --license <id> --by "ops@example.com" --note "ticket 1003"
```

`list` shows every licence, including pending ones; `revoke` requires
`--by` and preserves the original approval fields. `prune --days 365`
removes old identity-request and rate-limit rows. `apns:identity --help`
works without Cloudflare credentials.

## Delivery order (APNs / Railway cutover)

1. Deploy the Worker, apply the D1 migration, then deploy the application.
   The application must see the identity routes before it offers vendor
   signing; if the application is upgraded first, its identity status stays
   in the manual-CSR fallback until services is live. The Worker takes billing,
   identity and ingest routes on `services.mattrax.app`; the Railway relay
   keeps `/v1/apns/push`, `/apns` and `/health`.
2. Copy the legacy MySQL rows into D1 before traffic moves:

   ```bash
   SOURCE_DATABASE_URL=mysql://… CLOUDFLARE_ACCOUNT_ID=… \
   CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
     pnpm --filter @mattrax/services db:import-legacy
   ```

   The import converts datetimes to UTC milliseconds, booleans to `0`/`1`,
   upserts every table and is safe to re-run. Keep
   `services_deployment_license` in the legacy MySQL database while the relay
   still validates self-hosted push licences; `pnpm license:issue` dual-writes
   to D1 and MySQL when both are configured.

3. Point Cloud's `MATTRAX_SERVICES_URL` at the Worker and rotate the Stripe
   webhook endpoint to the Worker URL. Run
   `pnpm --filter @mattrax/services entitlements:reconcile` after old
   services instances drain so revision-0 rows are promoted and every tenant is
   repushed.
4. Once the main binary owns push delivery, remove the Railway service and
   promote the Worker to a Custom Domain for the whole origin.

Routing both runtimes from one hostname relies on Cloudflare route specificity:
the Worker triggers only the billing, ingest and webhook paths, so the Railway
origin still receives APNs requests. Do not enable a Worker Custom Domain on
the services hostname until step 4.
