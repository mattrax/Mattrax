# Production cutover: Railway, CloudFront and services D1

This is the operator checklist for moving the hosted application from the
Cloudflare Worker to Railway behind CloudFront, and the services deployment
from the legacy Node host to the Cloudflare Worker with D1. The code for this
cutover is merged; everything below is infrastructure work that needs dashboard
access, DNS, Stripe, Apple and Cloudflare credentials.

For the host move itself see [Railway hosting](/operations/railway) and
[CloudFront edge](/operations/cloudfront). For the services Worker see the
`apps/services/README.md` in the repository.

## Code-side status

- Railway image, `/data` volume, one-replica guidance and the edge origin
  secret exist in `apps/docker` and `docs/operations/railway.md`.
- CloudFront viewer mTLS, forwarded headers and trust-store guidance exist in
  `docs/operations/cloudfront.md`.
- Services D1 schema, migrations, legacy import and `GET /health/db` exist in
  `apps/services`.
- Vendor-signed APNs identities now validate every Apple WWDR intermediate
  (G2–G6), not only G3, and the returned plist carries the matching chain.
- Deployment identity (Ed25519 key pair, fingerprint-derived `dp_…` id,
  registration, heartbeat and signed usage) exists and is documented on
  [Deployment identity](/operations/deployment-identity).

## Before the window

- Make `ghcr.io/mattrax/mattrax` public, or add registry credentials in
  Railway. The package is private by default.
- Back up MySQL and `/data` (or R2), and record the current DNS TTL.
- Create a staging Railway service and CloudFront distribution, then repeat
  this checklist there.
- Decide the deployment origin. It must stay the hostname already embedded in
  every device profile (`ServerURL`).
- Provision the Worker secrets: `STRIPE_SECRET_KEY`,
  `STRIPE_WEBHOOK_SECRET`, `SERVICES_TOKEN`, `POSTHOG_KEY`,
  `CLOUD_APPLE_VENDOR_CERT`, `CLOUD_APPLE_VENDOR_KEY`.
- Confirm the real Apple vendor certificate validates. The services Worker
  reports the vendor identity as `error` when it does not; the validator now
  tries G2–G6. If Apple issues the certificate under a new intermediate, add its
  PEM to `packages/apns/src/appleCerts.ts` (and its root), extend the
  `APPLE_WORLDWIDE_DEVELOPER_RELATIONS_AUTHORITIES` list, redeploy the services
  Worker, and verify the identity reports `approved` before enabling vendor
  signing. Do not disable validation.

## Services Worker and D1

1. Create the D1 database and set `MATTRAX_SERVICES_D1_ID`,
   `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.
2. Apply migrations:

   ```bash
   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… \
   MATTRAX_SERVICES_D1_ID=… pnpm --filter @mattrax/services db:migrate
   ```

3. Import legacy MySQL billing rows:

   ```bash
   SOURCE_DATABASE_URL=mysql://… CLOUDFLARE_ACCOUNT_ID=… \
   CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
     pnpm --filter @mattrax/services db:import-legacy
   ```

4. Deploy the Worker and verify `GET /health`, `GET /health/db`, and one
   Stripe test-mode webhook (200, entitlement push, duplicate 200).
5. Point `MATTRAX_SERVICES_URL` and the Stripe webhook endpoint at the Worker.
6. Keep the legacy MySQL licence table and Railway relay until the host move is
   complete.

## APNs identity approvals

1. Configure `CLOUD_APPLE_VENDOR_CERT`/`CLOUD_APPLE_VENDOR_KEY` on the services
   Worker.
2. Approve each deployment that should use vendor signing:

   ```bash
   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
     pnpm --filter @mattrax/services apns:identity approve \
       --license <id> --by <operator>
   ```

3. Verify `apns:identity status/list` and that tenants see `approved`.
   Pending tenants keep the manual BYO CSR path.
4. Test one CSR in Apple's Push Certificates Portal and upload the resulting
   certificate.

## Railway origin

1. Deploy `ghcr.io/mattrax/mattrax:<version>` with one replica.
2. Mount `/data`, bind MySQL, and set `ORIGIN`, `AUTH_SECRET`,
   `DATABASE_URL`, `MATTRAX_VERSION` and the integration environment.
3. Set `MATTRAX_EDGE=cloudfront` and `MATTRAX_EDGE_ORIGIN_SECRET` (32+
   characters) before exposing the Railway domain.
4. Verify `/api/health`, `/api/ready`, login, and one Apple and one Windows
   check-in directly against the origin secret.

## CloudFront

1. Create the distribution with the production hostname and Railway as origin.
2. Forward all viewer headers, cookies and query strings. Cache nothing for
   `/api`, `/mdm` and `/scim`.
3. Add the origin secret as an origin custom header and the viewer-request
   function from the CloudFront guide.
4. Configure viewer mTLS with the Apple roots and every current/retired tenant
   SCEP CA. Check the 25-certificate and 1 MB limits, and disable HTTP/3.
5. Record the manual trust-store rotation procedure; CloudFront reads the S3
   bundle once.

## DNS cutover and validation

1. Lower DNS TTL, then point the hostname at CloudFront.
2. Through CloudFront, test: health, readiness, dashboard login, one Apple
   check-in, one Windows management request, one SCEP renewal, file
   upload/download, and a backup.
3. Confirm the cron leader lock runs once and a second replica skips.
4. Confirm analytics and usage arrive with the stable `dp_…` deployment id.
5. Keep the Cloudflare Worker route warm for a full check-in cycle.

## Cleanup and rollback

- Retire the Railway APNs relay and the old services deployment only after the
  Worker has handled a full cycle.
- Rotate the origin secret and any temporary credentials.
- Archive or drop the old MySQL services tables after the D1 import is
  verified, and update runbooks, monitoring and the status page.
- Rollback: restore DNS to the Cloudflare Worker, stop Railway (or set
  `MATTRAX_EDGE=off`), and copy `/data/storage` back to R2 before the Worker
  resumes uploads/backups. Restore the previous Stripe webhook endpoint and
  services URL if the Worker rollout failed.

## Verification commands

```bash
# Liveness and readiness through the edge
curl -fsS https://<host>/api/health
curl -fsS https://<host>/api/ready

# The deployment id is the fingerprint-derived dp_… value
curl -fsS https://<host>/api/ready | jq -r .deploymentId

# Services D1 connectivity
curl -fsS https://services.mattrax.app/health/db

# Vendor identity state
pnpm --filter @mattrax/services apns:identity list
```

The remaining follow-ups from the cutover issue (dashboard browser analytics
on the stable deployment id, a replay/nonce ledger for signed usage and
heartbeats, and a durable push outbox) are not cutover blockers and stay
tracked separately.
