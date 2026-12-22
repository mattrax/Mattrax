---
# Search title; the page heading below is what readers see.
title: "Self-hosted MDM with Docker, SQLite or MySQL"
titleSuffix: "Mattrax Docs"
description: "Self-host Mattrax, the open-source MDM, from a single Docker image, with or without Mattrax Services for Apple push certificates and email."
---

# Self-hosting

Mattrax is open source under the AGPL-3.0 and runs from a single container
image. A self-hosted server is a complete MDM: enrollment, policies, software,
deployments and device actions all run on your own infrastructure, and the
server never needs Mattrax to be online to manage devices.

A few jobs need something from outside your network. Apple only issues push
certificates to requests signed by an MDM vendor, and admins need an email
sign-in code delivered somewhere. Mattrax Services handles both for you. You
can also do without it and supply them yourself.

## Choose a setup

|                                | With Mattrax Services                                          | Without Mattrax Services                                                           |
| ------------------------------ | -------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| Apple push (APNs) certificate  | `mttx apple apns setup` gets the request vendor-signed for you | You need your own Apple MDM vendor certificate and must sign each request yourself |
| Email sign-in codes and alerts | Sent from `services@mattrax.app`, with no DNS setup            | You configure your own SMTP server                                                 |
| APNs expiry reminders          | Emailed 30 and 7 days before expiry                            | Shown as warnings in `mttx apple apns status`, `mttx validate` and the console     |
| Windows and Android management | Unchanged                                                      | Unchanged                                                                          |
| Cost                           | $10 per tenant per month, first 30 days free                   | Free                                                                               |

Choose **with Mattrax Services** if you manage Apple devices and don't already
hold an MDM vendor certificate. Getting one from Apple takes an approved Apple
Developer account and a yearly renewal. With Services, it's one command and a
card.

Choose **without Mattrax Services** if you already have a vendor
certificate and an SMTP relay, only manage Windows and Android, or need a
server that never contacts mattrax.app.

Services is linked per tenant, so you can switch later in either direction.
Linking or unlinking doesn't touch enrolled devices. See [Pricing](./pricing.md)
for what Services and the optional support contract cost.

## Run the container

The image is published to
[GitHub Container Registry](https://github.com/mattrax/Mattrax/pkgs/container/mattrax):

```bash
docker run -d --name mattrax \
  -p 9005:9005 \
  -v mattrax-data:/opt/mattrax \
  -e MATTRAX_SECRET_KEY="$(openssl rand -base64 32)" \
  -e MATTRAX_PUBLIC_URL="https://mdm.example.com" \
  ghcr.io/mattrax/mattrax:latest
```

The image defaults to SQLite and local file storage under `/opt/mattrax`, so it
runs without a database or object store. Point it at MySQL and S3 when you need
shared or durable storage for a larger deployment.

Set `MATTRAX_PUBLIC_URL` to the public HTTPS origin that devices and browsers
use. Enrollment links and passkeys are tied to this origin. Put an HTTPS reverse
proxy in front of the container and forward to port `9005`.

The image includes a health check against `GET /api/v1/health`. Everything —
the web UI, API, Apple routes and Android device management — is served on port
`9005`. Android devices use standard HTTPS plus application-layer encrypted
envelopes, so no extra ports or client certificates are needed. See
[Android](./management/android.md).

The container is the same with or without Mattrax Services. The choice is made
per tenant once the server is running.

### Image tags

| Tag                             | Tracks                                                                                          |
| ------------------------------- | ----------------------------------------------------------------------------------------------- |
| `latest`                        | The newest stable release.                                                                      |
| `<version>` / `<major>.<minor>` | An immutable release tag. Pre-releases, such as `0.2.0-beta.1`, only get their own version tag. |
| `sha-<short>`                   | The release built from a specific commit.                                                       |

Images are built for `linux/amd64` and `linux/arm64`. The release workflow is
the only publisher.

## Configuration

| Setting          | Environment variable           | Default                                                                 |
| ---------------- | ------------------------------ | ----------------------------------------------------------------------- |
| Public origin    | `MATTRAX_PUBLIC_URL`           | Debug: `http://localhost:9005`. Release: required.                      |
| Listen address   | `MATTRAX_LISTEN_ADDR`          | `0.0.0.0:9005`                                                          |
| Data directory   | `MATTRAX_DATA_DIR`             | Debug: `<crate>/data`. Release: `/opt/mattrax`.                        |
| Database         | `MATTRAX_DATABASE_URL`         | `sqlite://<data-dir>/mattrax.db`                                        |
| File storage     | `MATTRAX_STORAGE_URL`          | `fs://<data-dir>/storage`                                               |
| Encryption key   | `MATTRAX_SECRET_KEY`           | Debug: generated at `<data-dir>/secret.key`. Release: required.         |
| Restart handoff  | `MATTRAX_RESTART_STATE_DIR`    | `<data-dir>/run`                                                        |
| Mattrax Services | `MATTRAX_SERVICES_URL`         | `https://mattrax.app`. `off` disables Cloud Services.                   |
| APNs             | `MATTRAX_APNS_URL`             | Apple production. For testing only.                                     |
| Mattrax Cloud    | `MATTRAX_CLOUD_PLATFORM_KEY`   | Unset. Setting it turns on Cloud mode.                                  |
| SMTP for email   | `MATTRAX_SMTP_URL`             | —                                                                       |
| Email sender     | `MATTRAX_EMAIL_FROM`           | Required with `MATTRAX_SMTP_URL`                                        |

Server settings come only from environment variables. There is no server config file, and `mattrax serve` takes no arguments: `--data-dir`, `--listen` and the storage URL argument are removed. A `.env` file in the working directory or a parent is loaded first, and variables already set win. `MATTRAX_BUCKET_URL` (an alias for `MATTRAX_STORAGE_URL`) and `MATTRAX_CLOUD_PLATFORM_KEY_ID` are removed.

`MATTRAX_SECRET_KEY` must be 32 random bytes encoded as base64, for example
`openssl rand -base64 32`, or `@/path` to read it from a file. Keep it stable: it encrypts secrets, PKI keys and
the Services link key at rest. Losing it means re-keying the Services link and
re-importing certificates.

Database URLs use `sqlite://<path>` or
`mysql://<user>:<password>@<host>:<port>/<database>`. Storage URLs use
`fs://<path>` (or `file://<path>`), `s3://<bucket>`, or an
`http(s)://<endpoint>/<bucket>` S3-compatible endpoint. S3 credentials come from
`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`; when
unset, `s3://` uses the EC2 instance's IAM role through instance metadata.
`AWS_ENDPOINT_URL` overrides the endpoint and `AWS_REGION` sets the region.

Back up the data directory, or the configured database and storage backend. The
server creates missing database tables on startup.

## Network access

Devices and browsers reach the server on its public URL over HTTPS. The server
itself makes outbound connections only for the features you use:

| Destination                                             | Port | When                                                            |
| ------------------------------------------------------- | ---- | --------------------------------------------------------------- |
| `api.push.apple.com`                                    | 443  | Managing Apple devices, to send push notifications              |
| `mattrax.app`                                           | 443  | The tenant is linked to Mattrax Services                        |
| `token.actions.githubusercontent.com`                   | 443  | GitHub Actions deploys, to verify GitHub's OIDC tokens          |
| Your identity provider                                  | 443  | Single sign-on, to fetch metadata or exchange OIDC codes        |
| Your SMTP relay, database and S3 endpoint               | —    | When configured                                                 |

Managed Apple devices also need to reach Apple's own services, including push
notifications on TCP 5223. Apple lists the hosts and ports in
[Use Apple products on enterprise networks](https://support.apple.com/en-us/101555).
If your firewall allows Apple's `17.0.0.0/8` range, the server and devices can
reach everything they need from Apple.

Android devices need nothing beyond the server's public URL, so Android
management works on a network with no internet access.

## Observability

The server logs to standard output. Set `RUST_LOG` to change the level, for
example `RUST_LOG=info,mattrax=debug,hyper=warn`. The default is `info`.

### OpenTelemetry

The server can also export traces and logs over OTLP/HTTP to any OpenTelemetry backend,
such as an OpenTelemetry Collector, Grafana, Honeycomb, Axiom or Sentry. Export
is off until you set an OTLP endpoint:

```bash
docker run -d --name mattrax \
  ... \
  -e OTEL_EXPORTER_OTLP_ENDPOINT="https://otlp.example.com" \
  -e OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer <token>" \
  -e OTEL_SERVICE_NAME="mattrax" \
  ghcr.io/mattrax/mattrax:latest
```

Every HTTP request produces one span with the OpenTelemetry HTTP attributes, the
matched route (`http.route`), and the endpoint's operation ID and group.

The server reads the standard OpenTelemetry environment variables:

| Environment variable                 | Does                                                                                          |
| ------------------------------------ | --------------------------------------------------------------------------------------------- |
| `OTEL_EXPORTER_OTLP_ENDPOINT`        | Base OTLP/HTTP endpoint. Setting it turns export on.                                          |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` | Endpoint for traces only. Also turns trace export on.                                         |
| `OTEL_EXPORTER_OTLP_LOGS_ENDPOINT`   | Endpoint for logs only. Also turns log export on.                                             |
| `OTEL_EXPORTER_OTLP_HEADERS`         | Comma-separated `key=value` headers, usually for authentication.                              |
| `OTEL_EXPORTER_OTLP_TRACES_HEADERS`  | Headers for traces only. Replaces `OTEL_EXPORTER_OTLP_HEADERS`.                               |
| `OTEL_EXPORTER_OTLP_LOGS_HEADERS`    | Headers for logs only. Replaces `OTEL_EXPORTER_OTLP_HEADERS`.                                 |
| `OTEL_SERVICE_NAME`                  | The `service.name` resource attribute. Defaults to the binary name.                           |
| `OTEL_RESOURCE_ATTRIBUTES`           | Extra comma-separated `key=value` resource attributes, such as `deployment.environment=prod`. |
| `OTEL_SDK_DISABLED`                  | `true` turns all export off.                                                                  |
| `OTEL_TRACES_EXPORTER`               | `none` turns trace export off.                                                                |
| `OTEL_LOGS_EXPORTER`                 | `none` turns log export off.                                                                  |
| `OTEL_BSP_*`                         | Batch span processor tuning, such as `OTEL_BSP_SCHEDULE_DELAY`.                               |
| `OTEL_BLRP_*`                        | Batch log processor tuning, such as `OTEL_BLRP_SCHEDULE_DELAY`.                               |

`RUST_LOG` filters exported spans and logs as well as the console. Exported
logs carry the trace and span ID of the request that wrote them. Metrics are
not exported.

## Set up with Mattrax Services

Mattrax Services is the hosted part of Mattrax at <https://mattrax.app>. A
linked tenant uses it for two things:

- **APNs vendor signing.** Mattrax holds an Apple MDM vendor key in AWS KMS and
  signs your tenant's push certificate requests with it. Your APNs private key
  is generated on your server and never leaves it; Services only sees the
  certificate request.
- **Email.** Sign-in codes and alerts, such as APNs certificate expiry, are
  sent from `services@mattrax.app` as "Self-hosted Mattrax". The email says it
  comes from your server, which Mattrax doesn't run. You don't need any DNS
  records.

Pushes still go straight from your server to Apple, and device traffic never
passes through Services.

### Link a tenant

From the tenant's configuration directory, run:

```bash
mttx services link
```

`mttx init` offers the same step when it creates a tenant. The command shows a
user code and a key fingerprint and opens mattrax.app. There you:

1. Sign in to a Services account with an email code. This account is separate
   from the tenant's own accounts, and one Services account can own many
   tenants.
2. Check that the code and fingerprint match the ones in your terminal, then
   approve the link.
3. Add a payment method in Stripe Checkout. The first 30 days are free.

The server generates an ML-DSA-65 key pair for the link, keeps the private key
encrypted at rest, and signs every request to Services with it. Services only
stores the public key.

### Create the APNs certificate

```bash
mttx apple apns setup
```

The server generates the APNs key and certificate request, and Services
vendor-signs the request. Upload the signed request at
<https://identity.apple.com/pushcert>, then import the certificate Apple gives
you. See [Apple](./management/apple.md#push-certificate) for the full flow and
yearly renewal.

### Day to day

| Command                | Does                                                              |
| ---------------------- | ----------------------------------------------------------------- |
| `mttx services status` | Shows the link, billing status, queued requests and any warnings. |
| `mttx services retry`  | Retries queued requests now and refreshes the link.               |
| `mttx services unlink` | Revokes the link and removes it from the server.                  |

Signing requests and email wait in the server's service outbox and are retried
in the background, so a short Services outage only delays them. Sign-in codes
are the exception: they're sent straight away with one attempt, and a failure
is shown to the person signing in. Services problems never affect
`GET /api/v1/health`, so a failing link or expiring certificate never restarts
the container.

Manage billing, download invoices and revoke links from the tenant's page on
mattrax.app. If billing lapses, queued requests wait until it's fixed. Pay on
mattrax.app, then run `mttx services retry`.

### Move a tenant to a new server

A link belongs to the server that holds its key. To move it, for example after
restoring onto a new host:

1. Open the tenant's page on mattrax.app and create a one-time re-key code.
2. On the new server, run `mttx services link --rekey tl_... --code <code>`.

The link keeps its ID, subscription and history. The old server stops working
with Services as soon as the new one takes over, and the Services account owner
gets an email naming both servers.

## Set up without Mattrax Services

Don't run `mttx services link`, and the tenant never contacts mattrax.app. You
take on the two jobs Services would have done.

### Email

Point the server at your own SMTP relay:

```bash
-e MATTRAX_SMTP_URL="smtps://user:password@smtp.example.com:465" \
-e MATTRAX_EMAIL_FROM="Mattrax <mdm@example.com>"
```

`MATTRAX_SMTP_URL` accepts:

- `smtps://` for implicit TLS.
- `smtp://...?tls=required` for STARTTLS.
- `smtp://...?tls=opportunistic` to use STARTTLS when offered.
- `smtp://` with no `tls` parameter for plaintext, for a relay on a trusted
  network only.

Encode special characters in the password, such as `#` as `%23`. Setting
`MATTRAX_SMTP_URL=log:` writes sign-in codes to the server log instead, which
is useful for a first test but not for production.

SMTP takes priority when it's set, so a linked tenant on a server with SMTP
configured still sends email through SMTP.

Without SMTP or Services, email sign-in is disabled. Accounts sign in with a
passkey or SSO. The operator's first access comes from the OAuth grant returned
when the tenant is created with `MATTRAX_ADMIN_TOKEN`, so register a passkey
then.

### Apple push certificate

Apple only issues an APNs certificate for a request signed by an Apple MDM
vendor certificate. To get your own:

1. Ask Apple to enable the MDM CSR certificate type on your Apple Developer
   account. It isn't available by default.
2. Create an MDM vendor certificate in the Apple Developer portal. It's valid
   for a year, and you renew it yourself.
3. For each tenant, generate an APNs key and certificate request and sign the
   request with your vendor certificate to produce Apple's push certificate
   request plist.
4. Upload the plist at <https://identity.apple.com/pushcert> and import the
   certificate with its key:

   ```bash
   mttx apple apns import cert.pem --key key.pem --apple-id it@example.com
   ```

`mttx apple apns setup` returns `503 services-signing-unavailable` on an
unlinked tenant. That's expected; use `import` instead. Expiry warnings still
appear in `mttx apple apns status`, `mttx validate`, `mttx deployment create`
and the console, but no reminder emails are sent, so keep your own reminder.
Renew the push certificate with the same Apple ID and topic. A topic change
forces every device to re-enroll.

If you don't manage Apple devices, skip this section. Windows and Android need
nothing from Services.

## Mattrax Cloud (hosted image)

This section is only for running Mattrax Cloud, the hosted service. A
self-hosted server doesn't need it.

Hosted Mattrax Cloud runs the standard binary or image in Cloud mode, which is
on when `MATTRAX_CLOUD_PLATFORM_KEY` is set. Without it the server is a normal
self-hosted server and core handlers work unchanged. In Cloud mode, the server
provisions a hosted tenant link when a tenant is created and enables the Cloud
billing endpoints (`POST /api/v1/tenants/{tenant}/services/cloud/checkout` and
`/portal`). Usage is reported hourly to Services, and hosted tenants over 5
active devices on the free tier get a `cloud_device_limit` warning and admin
email. The server also proxies the web UI's PostHog analytics at `/ph_4DkU/*`
and embeds `analytics: true` in the web UI's document at startup, which turns
them on in the browser.

Configure the platform key with these environment variables:

| Setting              | Environment variable            | Required                 |
| -------------------- | ------------------------------- | ------------------------ |
| Platform private key | `MATTRAX_CLOUD_PLATFORM_KEY`    | Enables Cloud mode       |
| Server origin        | `MATTRAX_PUBLIC_URL`            | Yes in Cloud mode        |
| SES region           | `AWS_REGION`                    | Yes in Cloud mode        |

`MATTRAX_CLOUD_PLATFORM_KEY` is the base64 PKCS#8 DER private key of a pure
ML-DSA-65 key pair. `MATTRAX_PUBLIC_URL` is sent as `server_origin` when a
hosted link is created. If the key is invalid, or set without a public URL or
`AWS_REGION`, the server fails at startup with a clear configuration error.

In Cloud mode the server sends tenant email (sign-in codes, APNs expiry
reminders and the device limit email) itself through Amazon SES in
`AWS_REGION`, instead of asking Services to send it. It uses the same
templates, sender (`Mattrax <hello@mattrax.app>`) and daily caps as Services.
Credentials come from `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, or
from the EC2 instance's IAM role, which needs `ses:SendEmail` on the
`mattrax.app` identity. `MATTRAX_SMTP_URL` still takes precedence when set.

The Worker's `PLATFORM_KEYS` JSON object must contain the matching platform
public key, keyed by the same ID (for example
`{"platform:1":"<base64 raw 1952-byte public key>"}`). Generate a key pair with
`mttx_services_sdk::SigningKey::generate()`, export `to_pkcs8_base64()` for
`MATTRAX_CLOUD_PLATFORM_KEY` and `public_key_base64()` for
`PLATFORM_KEYS`. Keep the private key secret.

If Services cannot be reached while creating a Cloud tenant, tenant creation
still succeeds and the generated link key is kept encrypted in a pending local
link row. The server retries provisioning in the background with backoff and
shows a `services_link_error` warning until the hosted link is created.
