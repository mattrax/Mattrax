# CloudFront in front of Railway

This guide puts CloudFront in front of the Railway Node host. It is the edge
replacement for the Cloudflare Worker's mTLS and client-IP handling, not a new
public hostname. Devices keep the `ServerURL` from their installed profile.

## Before you start

- `ORIGIN` stays the **same** hostname the Worker used, for example
  `https://e.mattrax.app`. A hostname change invalidates Apple profiles,
  Windows discovery artefacts, Android Pub/Sub audiences and existing passkeys.
- The Railway service is deployed and its `/api/health` is green (see
  [Railway hosting](/operations/railway)).
- You have an ACM certificate in **us-east-1** for the public hostname.
- DNS and TLS cutover are manual. Keep the Worker route until a device
  check-in, a Windows management call and a dashboard login have succeeded
  through CloudFront.

## Distribution shape

- **Origin**: the Railway public domain, for example
  `https://mattrax-production.up.railway.app`.
- **Alternate domain name (CNAME)**: the canonical `ORIGIN` hostname.
- **Viewer certificate**: the us-east-1 ACM certificate.
- **Viewer protocol policy**: redirect HTTP to HTTPS. Minimum TLS 1.2.
- **HTTP/3**: disable it for the distribution. Viewer mTLS is not supported on
  HTTP/3; CloudFront requires an HTTP/2-capable distribution.
- **Allowed methods**: GET, HEAD, OPTIONS, PUT, POST, PATCH, DELETE.
- **Cache policy**: `CachingDisabled` for the whole distribution. The dashboard
  is server-rendered, and `/api`, `/mdm` and `/scim` must never be cached.

The host is small enough that no caching is the safest configuration. If static
assets are cached later, keep `/api/*`, `/mdm/*` and `/scim/*` on a separate
behavior with caching disabled.

## Origin request policy

Create one custom origin-request policy and attach it to the default behavior.
The policy must forward everything the app needs, because cookies, the
`Authorization` header, tenant tokens and MDM bodies are not forwarded by
default.

| Setting       | Value                                                       |
| ------------- | ----------------------------------------------------------- |
| Headers       | **All viewer headers and the following CloudFront headers** |
| Cookies       | **All**                                                     |
| Query strings | **All**                                                     |

Add these CloudFront headers to the policy:

- `CloudFront-Viewer-Address`
- `CloudFront-Viewer-Cert-Present`
- `CloudFront-Viewer-Cert-Subject`
- `CloudFront-Viewer-Cert-Serial-Number`
- `CloudFront-Viewer-Cert-Sha256`
- `CloudFront-Viewer-Cert-Pem`

The adapter ignores the PEM if it is absent, but Windows needs it to carry the
leaf certificate through WSTEP. Serial and subject are mandatory for a device
identity. The adapter requires `CloudFront-Viewer-Cert-Present: 1`; a missing
header is treated as no certificate, and `0` is the normal browser case in
optional mode.

### Host header

"All viewer headers and the following CloudFront headers" forwards the viewer
`Host` (the public hostname) to the origin. Railway routes by its own service
domain, so add a viewer-request CloudFront Function that sets the origin host:

```js
import cf from "cloudfront";

function handler(event) {
  cf.updateRequestOrigin({ hostHeader: "mattrax-production.up.railway.app" });
  return event.request;
}
```

Use **JavaScript runtime 2.0** for the function; origin modification is not
available in runtime 1.0. Replace the value with the Railway origin domain. Do
not include `https://` or a port. If the Railway service is instead mapped to a
custom origin hostname that already matches the viewer Host, this function can
be omitted; test it first.

The Node server uses `ORIGIN` for links, cookies and WebAuthn, so the Railway
hostname is not exposed to users.

## Origin custom header (the edge secret)

Set an origin custom header on the CloudFront origin:

| Header                  | Value                                     |
| ----------------------- | ----------------------------------------- |
| `x-mattrax-edge-secret` | a random secret of at least 32 characters |

CloudFront overwrites any viewer-supplied value with this configured value.
Generate it once and set the exact same value as
`MATTRAX_EDGE_ORIGIN_SECRET` on Railway:

```bash
openssl rand -base64 48
```

Set `MATTRAX_EDGE=cloudfront` on Railway and redeploy. The Node boundary then:

1. rejects any request that does not carry the secret (except `GET`/`HEAD`
   `/api/health`, used by Railway's own healthcheck);
2. removes every caller-supplied `x-device-identity-*`,
   `x-mattrax-*`, `CloudFront-*`, `x-forwarded-*`, `x-real-ip`,
   `cf-connecting-ip` and `forwarded` header;
3. maps the CloudFront certificate subject, serial, SHA-256 and PEM to the
   internal device identity, and `CloudFront-Viewer-Address` to the client
   address;
4. marks the request for the shared API runtime, which preserves only that
   verified bundle.

A direct request with no secret gets `403 Forbidden`. Do not expose the secret
in the repository, a build log or a screenshot.

## Viewer mTLS

CloudFront terminates viewer TLS, so it performs the client-certificate
handshake that Cloudflare used to do. Configure viewer mTLS in **optional**
mode: browsers and the dashboard connect without a client certificate, while a
certificate a device presents must verify against the trust store.

The trust store must contain:

- the Apple device identity trust roots, and
- every tenant SCEP CA that signs Apple or Windows identities, including
  retired anchors still inside their overlap window.

CloudFront will reject a presented certificate that is not in the trust store,
so refresh the store after a tenant CA is created, rotated or imported. The
same MySQL query as the self-hosted Caddy guide produces the tenant part:

```sql
SELECT cert_pem FROM scep_ca
UNION
SELECT cert_pem FROM scep_ca_trust
WHERE trust_until > UTC_TIMESTAMP();
```

Concatenate the Apple roots and that output into one PEM bundle, validate it
with OpenSSL, then upload it as the CloudFront viewer-mTLS trust store:

```bash
openssl crl2pkcs7 -nocrl -certfile bundle.pem |
  openssl pkcs7 -print_certs -noout >/dev/null
```

### Trust-store quota

CloudFront's default limits are **25 certificates per CA bundle**, **1 MB per
bundle**, **16 KB per certificate** and **chain depth 4**. Those are account
quotas, not a 64 KB cap; the certificate-count limit is the one that usually
bites a multi-tenant deployment. Count before cutover:

```bash
grep -c -- '-----BEGIN CERTIFICATE-----' apple-roots.pem
docker compose -f apps/docker/docker-compose.yml exec -T mysql \
  sh -c 'mysql --batch --raw --skip-column-names -umattrax -p"$MYSQL_PASSWORD" mattrax -e "
    SELECT
      (SELECT COUNT(*) FROM scep_ca) AS current_cas,
      (SELECT COUNT(*) FROM scep_ca_trust
       WHERE trust_until > UTC_TIMESTAMP()) AS retired_cas;
  "'
```

The total (Apple roots + current tenant CAs + retired tenant CAs) must fit in
the quota with headroom for the next rotation. If it does not:

- request a Service Quotas increase for CloudFront's **Number of certificates
  in CA bundle** and, if needed, **CA bundle size**; and
- plan tenant-CA retirement so the bundle shrinks as trust windows expire.

A per-tenant strategy is only needed if the quota cannot be raised. Splitting
tenants across distributions/trust stores means separate hostnames and a
profile refresh (the installed `ServerURL` is the hostname). CloudFront
passthrough mode avoids the trust store but requires the origin to validate the
client chain and possession; this slice does not implement that path, so do not
use it as an unreviewed fallback.

Even with a broad trust store, Mattrax still verifies the device signature and
tenant CA in the application; CloudFront verification is an additional gate,
not the authorization decision.

### Trust-store rotation

CloudFront reads the CA bundle from S3 **once** when the trust store is created.
It does not follow later S3 changes, and has no CRL support. After adding a
tenant CA or retiring one:

1. rebuild and validate `bundle.pem`;
2. upload it to the configured S3 object;
3. edit the trust store and choose **Update trust store**;
4. verify the trust store shows the expected certificate count;
5. test a Windows management call and an Apple check-in before removing the
   previous CA from the bundle.

Keep a known-good bundle for rollback. The distribution association stays in
place during the update.

The certificate headers only reach the origin because the origin request policy
forwards them. If devices fail to check in with no certificate logged, check
that header forwarding, the strict `CloudFront-Viewer-Cert-Present: 1` header,
and the trust store first.

## DNS and cutover

1. Lower the public hostname's TTL well before the change.
2. Create the distribution, test it with a hosts-file override or a temporary
   alias that does **not** move real traffic.
3. Verify through CloudFront:
   - `GET /api/health` returns 200.
   - `GET /api/ready` reports the database, `/data` and mailer.
   - A dashboard login works.
   - One Apple check-in and one Windows management request succeed, with the
     expected device in the audit log.
4. Point the hostname's DNS at CloudFront. Keep the Worker route until the
   next full check-in cycle and dashboard verification.
5. Roll the Worker back by restoring DNS; no data migration is required except
   object storage (see below).

Do not change `ORIGIN`. The generated Apple `ServerURL` is
`${ORIGIN}/mdm/apple/mdm`; Windows discovery and Android Pub/Sub use the same
origin. CloudFront must be an alias on that exact hostname. If the hostname must
change, treat it as a device migration with profile refresh or re-enrollment,
not a hosting cutover.

### Storage during cutover

The Node runtime keeps objects on the Railway `/data` volume, not Cloudflare
R2. Objects uploaded while Railway is live are not visible to the Worker. Keep
Railway read-only after rollback long enough to copy `/data/storage` back to R2
using the same keys, or accept that uploads made during the Railway window are
unavailable until copied. See [Railway hosting](/operations/railway#storage).

## Body, URL and header limits

- CloudFront's maximum request line plus headers is 32,768 bytes, and a URL is
  limited to 8,192 bytes. Large MDM bodies are normal; large headers are not.
- The CloudFront request-body quota is 64 GB. AWS WAF body inspection (default
  16 KB on CloudFront-scoped ACLs) does not itself reject a request, but do not
  add a WAF rule that blocks large MDM or diagnostics uploads.
- Do not attach a Lambda@Edge function with body access: viewer bodies are
  truncated at 40 KB and origin bodies at 1 MB. The host-header CloudFront
  Function above does not read the body.
- Node's default maximum HTTP header size is 16 KB. The forwarded certificate
  PEM plus the app's cookies normally fit, but a large trust chain or many
  oversized app headers can exceed it. If you see `431` or connection resets
  before the app logs a request, raise it in the container with
  `NODE_OPTIONS=--max-http-header-size=32768` (matching CloudFront's 32,768
  header limit) and keep total client headers under that bound.
- Mattrax applies its own limits (for example the Windows diagnostics upload
  cap). Those remain authoritative; CloudFront is not the place to shrink them.

## Certificates and rotation

- The public viewer certificate is an ACM certificate in us-east-1. Renew it
  through ACM; do not pin a certificate in the app.
- The CloudFront-to-Railway origin connection uses the Railway certificate.
  Keep the origin protocol HTTPS-only and do not enable a proxy that rewrites
  the hostname unexpectedly.
- Rotate the edge origin secret by updating it on Railway first, then on
  CloudFront. There is a short window of 403s while the two values differ;
  schedule it with the traffic window. Never log the old or new value.

## Observability and health

- **CloudFront**: watch 4xx/5xx rates, origin latency and cache statistics in
  the distribution metrics. Enable standard logs if you need per-request
  records; they contain the viewer IP and path, so treat them as personal data.
- **Railway**: `GET /api/health` is polled by Railway for deployment health.
  Only `GET`/`HEAD` on that exact path bypass the origin secret; `/health` and
  other methods do not. `/api/ready` is the deep check; through CloudFront it
  carries the origin secret automatically. A direct call needs
  `x-mattrax-edge-secret`.
- If you add a CloudFront origin health check, point it at `GET /api/health`
  (the one exempt request) or configure the same custom header; otherwise the
  origin correctly answers 403.
- **Common errors**:
  - `403` from the Node origin: the origin secret is missing or mismatched, or
    `MATTRAX_EDGE` is set without the secret.
  - `403` from CloudFront before the origin: the viewer certificate failed the
    trust store check, or WAF blocked the request.
  - `502/504`: Railway is down, the origin HTTPS port is wrong, or the
    host-header function points at the wrong service.
  - Device check-ins work but audit IPs are missing: the origin request policy
    is not forwarding `CloudFront-Viewer-Address`.
  - IPv6 clients share a rate-limit bucket or audit address: check the
    `CloudFront-Viewer-Address` value and the adapter version. CloudFront sends
    unbracketed `IPv6:port`; the final `:port` must be removed with
    `lastIndexOf(":")`, not treated as part of the address. A 5-digit port must
    not collapse the key to `local`.
  - Windows identity is missing while Apple works: the PEM header is not
    forwarded, `CloudFront-Viewer-Cert-Present` is not exactly `1`, or the
    certificate has no CN.

## Rollback to Cloudflare

1. Restore the hostname's DNS to the Worker route (or re-enable it).
2. Keep the CloudFront distribution in place but unused; it does not need to
   be deleted during the rollback window.
3. On Railway, either stop the service or set `MATTRAX_EDGE=off`. The Worker
   does not use the CloudFront secret.
4. Reconcile `/data/storage` with R2 before relying on the Worker for uploads
   and backups.
5. Roll the Worker back to the previous deployment if the problem is code.
   MySQL migrations are forward-only; only roll back code compatible with the
   current schema.

The Worker's cron and relay do not depend on CloudFront. Keep its secrets and
deployment available until the rollback window closes.

## Residual risks

- The Railway origin domain is publicly reachable. The app rejects requests
  without the origin secret, but anyone who learns the secret can forge device
  identity if they can reach the origin. Keep it in a secret manager, rotate
  it, and restrict the origin with Railway or a WAF/IP allowlist where the
  platform supports it.
- CloudFront's trust store is a second copy of tenant CA material. A missed CA
  update fails closed for those devices.
- The edge adapter is opt-in. If `MATTRAX_EDGE=cloudfront` is set without the
  CloudFront distribution and secret, every non-health request is rejected.
