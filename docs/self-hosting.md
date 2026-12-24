---
# Search title; the page heading below is what readers see.
title: "Self-hosted MDM with Docker, SQLite or MySQL"
titleSuffix: "Mattrax Docs"
description: "Self-host Mattrax, the open-source MDM, from a single Docker image, with your own identity provider or Mattrax SSO, and optionally Mattrax Cloud Services for Apple push certificates."
---

# Self-hosting

Mattrax is open source under the AGPL-3.0 and runs from a single container
image. A self-hosted server is a complete MDM: enrollment, policies, software,
deployments and device actions all run on your own infrastructure, and the
server never needs Mattrax to be online to manage devices.

The server stores no passwords and sends no email. People sign in to a tenant
through the identity providers its configuration names: your own SAML or OIDC
provider, or Mattrax SSO, which is provided by Mattrax Cloud Services. A few jobs need something from
outside your network. Apple only issues push certificates to requests signed by
an MDM vendor, and Mattrax Cloud Services does that signing for you if you link
a tenant to it. You can also do without it and supply the certificate yourself.

## Choose a setup

|                               | With Mattrax Cloud Services                                    | Without Mattrax Cloud Services                                                     |
| ----------------------------- | -------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| Sign-in to tenants            | Mattrax SSO (`provider: mattrax`), or your own provider        | Your own SAML or OIDC provider, set in each tenant's configuration                 |
| Apple push (APNs) certificate | `mttx apple apns setup` gets the request vendor-signed for you | You need your own Apple MDM vendor certificate and must sign each request yourself |
| Warnings                      | Shown in `mttx tenant show`, the dashboard and `mttx validate` | Shown in `mttx apple apns status`, `mttx validate` and the dashboard               |
| Windows and Android management | Unchanged                                                     | Unchanged                                                                          |
| Cost                          | $10 per month for each self-hosted tenant link, first 30 days free per organisation | Free                                                       |

Choose **with Mattrax Cloud Services** if you manage Apple devices and don't
already hold an MDM vendor certificate. Getting one from Apple takes an approved
Apple Developer account and a yearly renewal. With Services, it's one command
and a subscription.

Choose **without Mattrax Cloud Services** if you already have a vendor
certificate, want no dependency on mattrax.app, or only manage Windows and
Android. Set `MATTRAX_SERVICES_URL=off` and configure your own identity provider.

Linking is per tenant, so you can switch later in either direction. Linking or
unlinking doesn't touch enrolled devices. See [Pricing](./pricing.md) for what
Services costs.

## Run the container

The image is published to
[GitHub Container Registry](https://github.com/mattrax/Mattrax/pkgs/container/mattrax):

```bash
docker run -d --name mattrax \
  -p 9005:9005 \
  -v mattrax-data:/opt/mattrax \
  -e MATTRAX_PUBLIC_URL="https://mdm.example.com" \
  -e MATTRAX_SECRET_KEY="$(openssl rand -base64 32)" \
  -e MATTRAX_TENANT_CREATORS="p256:<your creator key>" \
  ghcr.io/mattrax/mattrax:latest
```

`MATTRAX_TENANT_CREATORS` says who may create tenants. Without it, any Mattrax
account Cloud Services grants creation to can create tenants. See
[Creating tenants](#creating-tenants).

The image defaults to SQLite and local file storage under `/opt/mattrax`, so it
runs without a database or object store. Point it at MySQL and S3 when you need
shared or durable storage, as in [Running more than one replica](#running-more-than-one-replica).

Set `MATTRAX_PUBLIC_URL` to the public HTTPS origin that devices and browsers
use. Every redirect, SAML metadata entry, DPoP check and device URL is built from
this one origin, so it must not change without a reason. Put an HTTPS reverse
proxy in front of the container and forward to port `9005`.

The image includes a health check against `GET /api/v1/health`. It reports the
server's version, storage and depot state, and the Cloud Services mode
(`off`, `self-hosted` or `cloud`). Everything, including the web UI, API, Apple
routes and Android device management, is served on port `9005`. Android devices
use standard HTTPS plus application-layer encrypted envelopes, so no extra ports
or client certificates are needed. See [Android](./management/android.md).

The container is the same with or without Mattrax Cloud Services. The choice is
made per tenant once the server is running.

### Image tags

| Tag                             | Tracks                                                                                          |
| ------------------------------- | ----------------------------------------------------------------------------------------------- |
| `latest`                        | The newest stable release.                                                                      |
| `<version>` / `<major>.<minor>` | An immutable release tag. Pre-releases, such as `0.2.0-beta.1`, only get their own version tag. |
| `sha-<short>`                   | The release built from a specific commit.                                                       |

Images are built for `linux/amd64` and `linux/arm64`. The release workflow is
the only publisher.

## Configuration

Server settings come only from environment variables. There is no server config
file, and `mattrax serve` takes no arguments. A `.env` file in the working
directory or a parent is loaded first, and variables already set win. Tenant
configuration (`mattrax.yaml`) is separate: it's your tenant's desired state,
and never holds server settings.

| Variable | Default | Notes |
| --- | --- | --- |
| `MATTRAX_PUBLIC_URL` | Debug: `http://localhost:9005`. Release: required. | The public origin. See [Run the container](#run-the-container). |
| `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` | |
| `MATTRAX_DATA_DIR` | Debug: `<crate>/data`. Release: `/opt/mattrax`. | Holds the development secret key and the local defaults below. |
| `MATTRAX_DATABASE_URL` | `sqlite://<data-dir>/mattrax.db` | `sqlite://` or `mysql://` |
| `MATTRAX_STORAGE_URL` | `fs://<data-dir>/storage` | `s3://`, `http(s)://` or `fs://` |
| `MATTRAX_SECRET_KEY` | Debug: generated at `<data-dir>/secret.key`. Release: required. | Base64 of 32 bytes, or `@/path`. |
| `MATTRAX_RESTART_STATE_DIR` | `<data-dir>/run` | Keep it short, for example `/opt/mattrax/run`. |
| `MATTRAX_SERVICES_URL` | `https://mattrax.app` | `off` disables Cloud Services. |
| `MATTRAX_APNS_URL` | Apple production | For testing only. |
| `MATTRAX_CLOUD_PLATFORM_KEY` | Unset | Setting it turns on Cloud mode. See [Mattrax Cloud](#mattrax-cloud-hosted). |
| `MATTRAX_TENANT_CREATORS` | `services` with Cloud Services on. Required with `MATTRAX_SERVICES_URL=off`. | Who may create tenants. See [Creating tenants](#creating-tenants). |
| `AWS_*`, `OTEL_*`, `RUST_LOG` | | Standard variables, read by their libraries. |

Every value is a flat string. `MATTRAX_SECRET_KEY` accepts `@/path`, which
reads the value from a file. That's how systemd credentials and Docker or Kubernetes secrets can be
mounted without putting them in the environment. Use `-e` or `--env-file` with
Docker. Mattrax Cloud uses a systemd `EnvironmentFile`.

`MATTRAX_SECRET_KEY` must stay stable. It encrypts secrets, certificate keys and
the Cloud Services link keys at rest. Losing it means every linked tenant must
be unlinked and linked again, and its secrets re-entered.

Database URLs use `sqlite://<path>` or
`mysql://<user>:<password>@<host>:<port>/<database>`. Storage URLs use
`fs://<path>`, `s3://<bucket>`, or an `http(s)://<endpoint>/<bucket>`
S3-compatible endpoint. S3 credentials come from `AWS_ACCESS_KEY_ID`,
`AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`. When unset, `s3://` uses the
EC2 instance's IAM role through instance metadata. `AWS_ENDPOINT_URL` overrides
the endpoint, and `AWS_REGION` sets the region.

The server creates missing database tables on startup. Back up the data
directory, or the configured database and storage backend.

## Creating tenants

Tenant creation needs a creation grant: a short-lived token signed by a creator
the server trusts. `MATTRAX_TENANT_CREATORS` lists the creators, separated by
commas, or is `none`:

| Entry | Meaning |
| --- | --- |
| `p256:<base64url>` | A creator key. Create one with `mttx creator-key create`, which prints this value. Whoever holds the key can create tenants with `mttx init`. |
| `services` | Cloud Services grants creation to any Mattrax account. Needs Cloud Services on. |
| `none` | Tenant creation is off. Can't be combined with other entries. |

Unset or empty means `services` when Cloud Services is on. With
`MATTRAX_SERVICES_URL=off` the server doesn't start until you set a creator key
or `none`. Setting the variable replaces the default: with only a creator key,
Cloud Services grants aren't accepted. A tenant created with a creator key
starts from the configuration `mttx init` builds: its sign-in provider and first
administrator. A tenant created through Cloud Services makes the Mattrax account
that created it its administrator.

## Sign-in

People sign in to a tenant through the providers its configuration names (see
[Single sign-on](./guide.md#single-sign-on) in the guide). When Cloud Services is
on, every tenant can also use Mattrax SSO, `provider: mattrax`, which signs in
any Mattrax account. It's the only provider that signs in at `/login` without a
tenant. A tenant's own sign-in link is `/login/<tenant>`.

Configure your identity provider with the server's own URLs. Register one
application per server, not one per tenant:

| Setting in your identity provider | Value |
| --- | --- |
| SAML entity ID (identifier) | `<public-url>/auth/sso/metadata` |
| SAML reply URL (ACS URL) | `<public-url>/auth/sso/acs` |
| OIDC redirect URI | `<public-url>/auth/sso/callback` |

## Running more than one replica

The server keeps no state between requests. Any replica can serve any request,
so you can run several behind a load balancer for availability or throughput:

- **Use MySQL and S3.** SQLite is a single file on one host, so every replica
  must share a database and object store. Set `MATTRAX_DATABASE_URL=mysql://…`
  and `MATTRAX_STORAGE_URL=s3://…`.
- **No sticky sessions.** Sessions are checked against the database on every
  request, so a load balancer can send any request to any replica.
- **Periodic work runs once.** Background jobs, such as the heartbeat to Cloud
  Services and purges, take a lease in the database. Only one replica runs each
  job per period.
- **Rate limits belong to the reverse proxy.** The server doesn't limit request
  rates itself. Put a rate limit on sign-in and enrollment routes in front of
  it.
- **Restarts are zero-downtime** when each replica gets its own
  `MATTRAX_RESTART_STATE_DIR` and the new process starts while the old one is
  still running (see [Zero-downtime restarts](#zero-downtime-restarts)).

## Network access

Devices and browsers reach the server on its public URL over HTTPS. The server
itself makes outbound connections only for the features you use:

| Destination                                             | Port | When                                                            |
| ------------------------------------------------------- | ---- | --------------------------------------------------------------- |
| `api.push.apple.com`                                    | 443  | Managing Apple devices, to send push notifications              |
| `mattrax.app`                                           | 443  | Cloud Services is on. Linking, Mattrax SSO and certificate signing |
| `token.actions.githubusercontent.com`                   | 443  | Only if a token provider uses GitHub Actions, to verify tokens |
| Your identity provider                                  | 443  | Sign-in, to fetch metadata, discovery and keys, and exchange codes |
| Your database and S3 endpoint                           | —    | When configured                                                 |

Mattrax refuses to contact private, loopback or link-local addresses when the
address comes from a tenant's configuration.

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

## Set up with Mattrax Cloud Services

Mattrax Cloud Services is the hosted part of Mattrax at <https://mattrax.app>.
A linked tenant uses it for two things:

- **Apple vendor signing.** Mattrax holds an Apple MDM vendor key and signs your
  tenant's push certificate requests with it. Your APNs private key is generated
  on your server and never leaves it. Services only sees the certificate request.
- **Mattrax SSO and organisations.** Mattrax accounts and organisations sign in
  to your tenants through Mattrax SSO, if their access entries use
  `provider: mattrax`.

Pushes still go straight from your server to Apple, and device traffic never
passes through Services. The server calls Services synchronously. If Services is
down, the request that needed it fails with "Mattrax Cloud Services is having an
issue, try again". Nothing is queued.

### Link a tenant

From the tenant's configuration directory, run:

```bash
mttx services link
```

The command opens an approval page on mattrax.app. There you:

1. Sign in to mattrax.app with a Mattrax account, and pick an organisation where
   you are an owner or admin.
2. Check the server address and tenant name shown on the page. If you signed in
   to the tenant with Mattrax SSO, only that account can approve, so a leaked
   link can't attach someone else's organisation.
3. Approve the link. If the organisation has no subscription, Stripe Checkout
   runs first, with a 30-day free trial that each organisation gets once.

The command waits until the link is active, then exits. If the link is already
active it reports that and exits successfully, so running it again after an
interruption is safe.

The server generates an ML-DSA-65 key pair for the link, keeps the private key
encrypted at rest, and signs every request to Services with it. Services stores
only the public key.

### Create the APNs certificate

```bash
mttx apple apns setup
```

The server generates the APNs key and certificate request and calls Services to
vendor-sign it. The plist is written in one step. Upload the signed request at
<https://identity.apple.com/pushcert>, then import the certificate Apple gives
you. See [Apple](./management/apple.md#push-certificate) for the full flow and
yearly renewal.

If Services can't sign the request, nothing is stored, and the command fails
with the error. If the organisation's billing doesn't allow signing, the error
includes a billing URL.

### Day to day

| Command                 | Does                                                                              |
| ----------------------- | --------------------------------------------------------------------------------- |
| `mttx tenant show`      | Shows the link, billing status, the enrollment URL and any warnings.              |
| `mttx services link`    | Links the tenant to an organisation. Does nothing if it's already linked.         |
| `mttx services unlink`  | Revokes the link and removes it from the server.                                  |

The server sends a heartbeat to Services every hour. It reports the origin, the
version and the active device count. Billing status comes back in the response
and appears in `mttx tenant show`. A link that never sends a heartbeat after it's
created is revoked automatically after 72 hours, so a crash during linking can't
bill forever.

Manage billing and revoke links on the tenant's page on mattrax.app. Revoking
stops the link's signing and billing. It doesn't take away access that a tenant
granted through the organisation claim. Organisation access is changed in the
tenant's access rules.

### Move a tenant to a new server

A link belongs to the tenant's key, not to the host. If you move the database and
keep the same `MATTRAX_SECRET_KEY`, the link moves with it. Set the new
`MATTRAX_PUBLIC_URL`, and the next heartbeat tells Services the new origin.

If you don't have the database, revoke the link on the tenant's page on
mattrax.app, then run `mttx services link` on the new server. Your organisation
keeps its access during this, because the organisation claim counts revoked
links too.

## Without Mattrax Cloud Services

Set `MATTRAX_SERVICES_URL=off` and the server never contacts mattrax.app. Each
tenant signs in through its own provider, and you take on the one job Services
would have done: the Apple push certificate.

Here is the setup, start to finish:

1. Create a creator key with `mttx creator-key create`, then start the
   container with `MATTRAX_SERVICES_URL=off`, your public URL, a secret key,
   and the key:

   ```bash
   docker run -d --name mattrax \
     -p 9005:9005 \
     -v mattrax-data:/opt/mattrax \
     -e MATTRAX_PUBLIC_URL="https://mdm.example.com" \
     -e MATTRAX_SECRET_KEY="$(openssl rand -base64 32)" \
     -e MATTRAX_SERVICES_URL=off \
     -e MATTRAX_TENANT_CREATORS="p256:<your creator key>" \
     ghcr.io/mattrax/mattrax:latest
   ```

2. Register the server in your identity provider using the URLs under
   [Sign-in](#sign-in). Assign the people who should be able to sign in.
3. From an empty directory, run `mttx init --server https://mdm.example.com`.
   Give the tenant a name, your identity provider and its first administrator.
   The tenant is created at once, unlinked.
4. Add more `tenant.access` entries and deploy. See the
   [guide](./guide.md#roles-and-access).

### Apple push certificate

Apple only issues an APNs certificate for a request signed by an Apple MDM
vendor certificate. To get your own:

1. Ask Apple to enable the MDM CSR certificate type on your Apple Developer
   account. It isn't available by default.
2. Create an MDM vendor certificate in the Apple Developer portal. It's valid
   for a year, and you renew it yourself.
3. For each tenant, generate an APNs key and certificate request, and sign the
   request with your vendor certificate to produce Apple's push certificate
   request plist.
4. Upload the plist at <https://identity.apple.com/pushcert> and import the
   certificate with its key:

   ```bash
   mttx apple apns import cert.pem --key key.pem --apple-id it@example.com
   ```

`mttx apple apns setup` refuses on an unlinked tenant. Use `import` instead.
Expiry warnings still appear in `mttx apple apns status`, `mttx validate`,
`mttx deployment create` and the dashboard. The server doesn't send email, so
keep your own reminder. Renew the push certificate with the same Apple ID and
topic. A topic change forces every device to re-enroll.

If you don't manage Apple devices, skip this section. Windows and Android need
nothing from Services.

## Mattrax Cloud (hosted)

This section is only for running Mattrax Cloud, the hosted service. A
self-hosted server doesn't need it.

Mattrax Cloud runs the same binary and code paths as a self-hosted server, in
Cloud mode. Cloud mode is on when `MATTRAX_CLOUD_PLATFORM_KEY` is set, and it
turns on these defaults:

- A linked tenant can't be unlinked, except by deleting it.
- Link completions carry a platform attestation, so the links are hosted and
  metered instead of billed per self-hosted link.

| Setting              | Environment variable            | Required                 |
| -------------------- | ------------------------------- | ------------------------ |
| Platform private key | `MATTRAX_CLOUD_PLATFORM_KEY`    | Enables Cloud mode       |
| Public origin        | `MATTRAX_PUBLIC_URL`            | Yes                      |

`MATTRAX_CLOUD_PLATFORM_KEY` is the base64 PKCS#8 DER private key of a pure
ML-DSA-65 key pair. The key ID is derived from the public key, so there's no
separate ID setting. The Services Worker's `PLATFORM_KEYS` object must contain
the matching public key under the same ID. Generate a key pair with
`mttx_services_sdk::SigningKey::generate()`, export `to_pkcs8_base64()` for
`MATTRAX_CLOUD_PLATFORM_KEY`, and use `public_key_base64()` for
`PLATFORM_KEYS`. Keep the private key secret. The server fails at startup with a
clear error if the key is invalid or `MATTRAX_PUBLIC_URL` is missing.

Cloud mode doesn't use Amazon SES, a mail server or a sign-in code. There's no
email to configure.

## Zero-downtime restarts

`mattrax serve` uses `ruse-restart`: the active process owns the public
listener and passes a duplicate to a new process over a Unix socket. Start the
new binary with the same `MATTRAX_LISTEN_ADDR` and `MATTRAX_RESTART_STATE_DIR`
while the old one runs. The old process keeps serving until the new process is
ready, then drains and exits. Keep the state directory short, for example
`/opt/mattrax/run`, because it holds a Unix control socket. Make it writable by
the server user with mode `0700`.

SQLite uses WAL and a busy timeout, so the overlapping old and new processes
can share the database during a handoff.