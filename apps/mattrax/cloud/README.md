# Mattrax Cloud

Mattrax Cloud runs one Mattrax server on EC2 behind CloudFront
(`manage.mattrax.app`). The server serves everything, including the embedded
web UI, the API docs and `openapi.json`. CloudFront caches responses at the
edge based on the server's `Cache-Control` headers.

## Deploying

```sh
apps/mattrax/cloud/deploy.sh
```

The script checks everything it needs before building, so a deploy can't fail
partway because of access:

- the local tools (`cargo`, `cargo-zigbuild`, `zig`, `pnpm`, `aws`, `ssh`) and
  the `aarch64-unknown-linux-musl` Rust target
- SSH to the server with passwordless `sudo`, the `mattrax` user and
  `/etc/mattrax/mattrax.env`, which must set `MATTRAX_PUBLIC_URL`,
  `MATTRAX_SECRET_KEY` and `MATTRAX_TENANT_CREATORS` (see "Mattrax Cloud (hosted)" in
  `docs/self-hosting.md`)
- AWS credentials for the `mattrax` profile (`aws sso login --profile mattrax`)
  and read access to the distribution, unless `--skip-cloudfront` is passed,
  which also skips the invalidation

It then builds the web UI and the aarch64 server, copies the binary and
`mattrax@.service` to the server, and starts a new `mattrax@<revision>.service`
next to the running one. `ruse-restart` hands the listener to the new process,
and the old one drains and exits. The script fails if the new process exits,
doesn't become the only running server, or fails `/api/v1/health` within 30
seconds. Finally it invalidates CloudFront and checks health through it.

The previous binary is kept at `/usr/local/bin/mattrax.prev`.

| Variable | Default |
| --- | --- |
| `MATTRAX_DEPLOY_HOST` | `ec2-user@mattrax2` (Tailscale) |
| `MATTRAX_PUBLIC_URL` | `https://manage.mattrax.app` |
| `MATTRAX_CLOUDFRONT_DISTRIBUTION_ID` | `ESAMVKL7TRRW2` |
| `AWS_PROFILE` | `mattrax` |

If no server is running, the script restarts the persistent `mattrax.service`
instead of handing off. `mattrax.service` is the unit started on boot.

## Server configuration

`/etc/mattrax/mattrax.env` is the server's only configuration. It's loaded by
systemd and holds:

- `MATTRAX_PUBLIC_URL=https://manage.mattrax.app`
- `MATTRAX_SECRET_KEY`, which also encrypts the server key
- `MATTRAX_TENANT_CREATORS=services`, so any Mattrax account can create tenants
- `MATTRAX_ANALYTICS=on` (see [Analytics](#analytics))
- the database URL (`MATTRAX_DATABASE_URL`) and the storage URL
  (`MATTRAX_STORAGE_URL`, see [Storage and tracing](#storage-and-tracing))

Everything else takes its default. Mattrax SSO is available to every tenant as
`provider: mattrax` because Cloud Services is on. The server sends no email, so there's no mail or SES configuration.

## Server key

The server's ML-DSA-65 server key is generated on first use and stored in the
database, encrypted with `MATTRAX_SECRET_KEY`. Its key ID must be in the Cloud
Services Worker's `HOSTED_SERVER_KEYS` (a JSON array), which makes this
server's tenants hosted: metered, and limited to 5 active devices without a
subscription. Get the key ID from `services.key_id` in
`https://manage.mattrax.app/api/v1/health`, or with `mttx services status`.

Never lose the database or `MATTRAX_SECRET_KEY`. Either loses the server key,
and the server would reappear to Cloud Services as a new server, cut off from
every tenant's subscription: Cloud Services keys each hosted tenant's billing on
the server key and the tenant ID. Back up the database and keep
`MATTRAX_SECRET_KEY` somewhere other than the instance, so a restore brings the
same key back.

## Analytics

With `MATTRAX_ANALYTICS=on` the web UI sends web analytics, web vitals and exceptions to
PostHog, in the same project as the landing site. Servers without it
send nothing: the server embeds `analytics: false` in the web UI's document, so
the browser never downloads PostHog's lazily loaded chunks, and the server
only mounts its `/ph_4DkU/*` proxy when `MATTRAX_ANALYTICS=on`.

The browser sends each PostHog request to `/ph_4DkU/<base64url path>` on the
same origin, so it stays within the `connect-src 'self'` CSP and filter lists
don't block it. The server forwards only `Content-Type`, `Content-Encoding`,
`User-Agent` and `X-Forwarded-For`, so cookies and `Authorization` never
reach PostHog. Autocapture, session replay and heatmaps are off, query strings
are dropped from captured URLs and the enrollment and approval paths (`/enroll/:token` and `/approvals/:id`) are redacted from paths.

## IAM role

The EC2 instance's `mattrax-cloud-ec2` instance profile and IAM role give the
server its AWS access through instance metadata, with no stored keys. The role
has one inline policy:

- `storage`: read, write and delete objects and multipart uploads in the
  storage bucket.

The `email` policy (`ses:SendEmail` on the `mattrax.app` identity) is no longer
needed, because the server sends no email. Remove it from the role by hand once
this change is deployed:

```sh
aws iam delete-role-policy --role-name mattrax-cloud-ec2 --policy-name email
```

## Storage and tracing

Production keeps files in the `mattrax-cloud-storage-101829795063-us-east-1`
S3 bucket in `us-east-1` using the `mattrax-cloud-ec2` IAM role attached
to the EC2 instance. The bucket blocks public access, uses SSE-S3 and aborts
incomplete multipart uploads after a day. The server's
`/etc/mattrax/mattrax.env` sets
`MATTRAX_STORAGE_URL=s3://mattrax-cloud-storage-101829795063-us-east-1` and
`AWS_REGION=us-east-1` (for S3); its credentials come from instance metadata.

Traces and logs are exported over OTLP to Axiom's `mattrax-production-traces`
and `mattrax-production-logs` datasets (linked with
`mattrax-production-metrics` in the `mattrax-production` correlation group)
when `/etc/mattrax/mattrax.env` sets:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://us-east-1.aws.edge.axiom.co
OTEL_EXPORTER_OTLP_HEADERS=Authorization=Bearer <ingest token>,x-axiom-dataset=mattrax-production-traces
OTEL_EXPORTER_OTLP_LOGS_HEADERS=Authorization=Bearer <ingest token>,x-axiom-dataset=mattrax-production-logs
OTEL_SERVICE_NAME=mattrax
OTEL_RESOURCE_ATTRIBUTES=deployment.environment=production
```

The logs headers replace the base headers rather than adding to them, so they
repeat the token. The ingest token only needs permission to ingest into the
traces and logs datasets.

## Server logs

Logs are read in the `mattrax-production-logs` dataset. The systemd journal
on the instance is only a fallback for when export to Axiom fails, so
`deploy.sh` installs `journald.conf` to cap it at 100 MB and 14 days.

## CloudFront

Distribution `ESAMVKL7TRRW2` has one origin and one behavior, so it doesn't
need to know which paths are dynamic:

- The origin is VPC origin `vo_AKeW0KZfJAMCEGzMyWGvRb` to EC2
  `i-0063ca4c222078114` on port 9005, with Origin Shield in `us-east-1`.
- The default behavior allows every method and caches `GET` and `HEAD`.
- The `MattraxOriginCacheControl` cache policy honors the server's
  `Cache-Control` (minimum and default TTL 0). It keys on query strings and
  normalized `Accept-Encoding` only.
- The `AllViewer` origin request policy forwards every header, cookie and
  query string, including `Authorization` and `Host`, without adding them to
  the cache key.

The server decides what the edge caches, and CloudFront doesn't vary on
cookies or `Authorization`. So a response that depends on the caller must
never be shared-cacheable. `mattrax serve` enforces this: every response gets
`Cache-Control: no-store` unless it sets its own. The only responses that set
a shared-cacheable `Cache-Control` are:

- hashed `/assets/*` files and `/api/docs/scalar.js`, `immutable` for a year
- the web UI's HTML, `/api/docs`, `/api/docs/internal`, `/api/openapi.json` and
  `/api/openapi.internal.json`, with
  `public, max-age=0, s-maxage=60, stale-while-revalidate=86400, stale-if-error=86400`,
  so browsers revalidate against the edge and the edge refreshes from the server
  every minute
- other files in the web UI build, `public, max-age=3600`

The server also sends the security headers and `Vary: Accept-Encoding` itself.

The CloudFront account must be on the pay-as-you-go plan for VPC origins,
Origin Shield, custom cache policies and more than five cache behaviors.

## Tenant hostnames

This setup isn't applied yet. The steps below are the plan. Nothing in this
section has been run.

Each tenant gets a default management host, `{tenant}.manage.mattrax.app`. Custom
tenant hostnames, such as `enterpriseenrollment.<customer domain>` or a
customer's own management host, use a second, multi-tenant CloudFront
distribution.

### Default tenant hosts

1. Request an ACM certificate in `us-east-1` for `manage.mattrax.app` and
   `*.manage.mattrax.app`. Validate it by DNS in Cloudflare. CloudFront only
   uses certificates from `us-east-1`.
2. Add `*.manage.mattrax.app` as an alternate domain name on distribution
   `ESAMVKL7TRRW2`, with that certificate.
3. Add the `Host` header to the `MattraxOriginCacheControl` cache key. Then a
   cached web UI response can never be served on a tenant host.
4. In Cloudflare, add a wildcard CNAME `*.manage` pointing at the distribution's
   domain name. Set it to DNS only (grey cloud), so CloudFront terminates TLS.
5. Set `MATTRAX_MANAGEMENT_URL=https://{tenant}.manage.mattrax.app` in
   `/etc/mattrax/mattrax.env`.

### Custom tenant hostnames

1. Create a connection group for the tenants, for example `mattrax-tenants`:

   ```sh
   aws cloudfront create-connection-group --name mattrax-tenants --enabled --no-ipv6-enabled --profile mattrax
   ```

   Its routing endpoint is the CNAME target for customers.
2. Create a CloudFront SaaS Manager multi-tenant distribution. Use the same VPC
   origin, `vo_AKeW0KZfJAMCEGzMyWGvRb`, and the same cache and origin request
   policies as `ESAMVKL7TRRW2`, with `Host` in the cache key. Check that the
   cache policy accepts `Host` before you rely on it.
3. Add a Cloudflare CNAME, DNS only, from `domains.manage.mattrax.app` to the
   connection group's routing endpoint.
4. Set `MATTRAX_DOMAIN_TARGET=domains.manage.mattrax.app` in
   `/etc/mattrax/mattrax.env`. Customers' CNAME records point at this name.
5. For each domain, first check that Mattrax serves it:

   ```sh
   curl -s -o /dev/null -w '%{http_code}\n' "https://manage.mattrax.app/.well-known/mattrax-tls?domain=enterpriseenrollment.acme.example"
   ```

   It must print `200`. Then create the distribution tenant:

   ```sh
   aws cloudfront create-distribution-tenant --cli-input-json file://tenant.json --profile mattrax
   ```

   With `ValidationTokenHost` set to `cloudfront`, CloudFront serves the
   validation token itself. So the customer's CNAME must already point at the
   routing endpoint, and it must have propagated, before the request completes.

   ```json
   {
     "DistributionId": "<multi-tenant distribution ID>",
     "ConnectionGroupId": "<connection group ID>",
     "Name": "acme-mdm",
     "Domains": [
       { "Domain": "enterpriseenrollment.acme.example" }
     ],
     "Enabled": true,
     "ManagedCertificateRequest": { "ValidationTokenHost": "cloudfront" }
   }
   ```

   If the customer's management host differs from `enterpriseenrollment.<domain>`,
   add it as a second entry in `Domains`.

Creating distribution tenants from Cloud Services is a follow-up. For now, an
operator runs these steps by hand.