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
an MDM vendor, and Mattrax Cloud Services does that signing for you while your
server is connected to it. You can also do without it and supply the certificate
yourself.

## Choose a setup

|                               | With Mattrax Cloud Services                                    | Without Mattrax Cloud Services                                                     |
| ----------------------------- | -------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| Sign-in to tenants            | Mattrax SSO (`provider: mattrax`), or your own provider        | Your own SAML or OIDC provider, set in each tenant's configuration                 |
| Apple push (APNs) certificate | `mttx apple apns setup` gets the request vendor-signed for you | You need your own Apple MDM vendor certificate and must sign each request yourself |
| Warnings                      | Shown in `mttx tenant show`, the dashboard and `mttx validate` | Shown in `mttx apple apns status`, `mttx validate` and the dashboard               |
| Windows and Android management | Unchanged                                                     | Unchanged                                                                          |
| Cost                          | Free. Self-hosted tenants aren't billed yet                    | Free                                                                               |

Choose **with Mattrax Cloud Services** if you manage Apple devices and don't
already hold an MDM vendor certificate. Getting one from Apple takes an approved
Apple Developer account and a yearly renewal. With Services, it's one command.

Choose **without Mattrax Cloud Services** if you already have a vendor
certificate, want no dependency on mattrax.app, or only manage Windows and
Android. Set `MATTRAX_SERVICES=off` and configure your own identity provider.

Cloud Services is on or off for the whole server, and you can switch later in
either direction. Switching doesn't touch enrolled devices. See
[Pricing](./pricing.md) for what Services costs.

## Run the container

The image is published to
[GitHub Container Registry](https://github.com/mattrax/Mattrax/pkgs/container/mattrax):

```bash
docker run -d --name mattrax \
  -p 9005:9005 \
  -v mattrax-data:/opt/mattrax \
  -e MATTRAX_PUBLIC_URL="https://mdm.example.com" \
  -e MATTRAX_SECRET_KEY="$(openssl rand -base64 32)" \
  -e MATTRAX_TENANT_CREATORS="secret:<hash from mttx setup-secret>" \
  ghcr.io/mattrax/mattrax:latest
```

`MATTRAX_TENANT_CREATORS` says who may create tenants. It's required: the
server doesn't start without it. See [Creating tenants](#creating-tenants).

The image defaults to SQLite and local file storage under `/opt/mattrax`, so it
runs without a database or object store. Point it at MySQL and S3 when you need
shared or durable storage, as in [Running more than one replica](#running-more-than-one-replica).

Set `MATTRAX_PUBLIC_URL` to the public HTTPS origin that devices and browsers
use. Every redirect, SAML metadata entry, DPoP check and device URL is built from
this one origin, so it must not change without a reason. Put an HTTPS reverse
proxy in front of the container and forward to port `9005`.

The image includes a health check against `GET /api/v1/health`. It reports the
server's version, storage and depot state, and the Cloud Services connection
under `services`: its `state` (`off`, `connected` or `disconnected`) and the
server's `key_id`. Everything, including the web UI, API, Apple
routes and Android device management, is served on port `9005`. Android devices
use standard HTTPS plus application-layer encrypted envelopes, so no extra ports
or client certificates are needed. See [Android](./management/android.md).

The container is the same with or without Mattrax Cloud Services. Only
`MATTRAX_SERVICES` differs.

### Image tags

| Tag                             | Tracks                                                                                          |
| ------------------------------- | ----------------------------------------------------------------------------------------------- |
| `latest`                        | The newest stable release.                                                                      |
| `<version>` / `<major>.<minor>` | An immutable release tag. Pre-releases, such as `0.2.0-beta.1`, only get their own version tag. |
| `sha-<short>`                   | The release built from a specific commit.                                                       |

Images are built for `linux/amd64` and `linux/arm64`. The release workflow is
the only publisher.

## Domains and TLS

Mattrax doesn't terminate TLS. A reverse proxy or CDN in front of it does. The
proxy must hold a certificate for every hostname that devices and browsers use,
and forward requests to port `9005` with the original `Host` header. Mattrax
uses the `Host` header to tell which tenant a request is for.

### Device management URLs

By default, every device uses `MATTRAX_PUBLIC_URL`. To give each tenant its own
management hostname, set `MATTRAX_MANAGEMENT_URL` to a template with `{tenant}`
as the whole leftmost label:

```bash
-e MATTRAX_MANAGEMENT_URL="https://{tenant}.mdm.example.com"
```

`{tenant}` becomes the tenant ID as a lowercase ULID, without the `tnt_` prefix.
The proxy needs a wildcard certificate for `*.mdm.example.com`.

Apple devices keep the management URL they enrolled with, and can't change it
without enrolling again. Choose the URL before you enroll Apple devices.

### Tenant domains

Each tenant proves its email domain with DNS. Set `tenant.domain` in
`mattrax.yaml`, then create these records. `mttx domains` prints them with your
tenant ID:

| Record | Type | Value |
| --- | --- | --- |
| `_mattrax.acme.example` | TXT | `mattrax-tenant=<tenant ID>` |
| `enterpriseenrollment.acme.example` | CNAME | `<MATTRAX_DOMAIN_TARGET>` |
| `androidenrollment.acme.example` | CNAME | The tenant's management host |
| `mdm.acme.example` | CNAME | `<MATTRAX_DOMAIN_TARGET>`, only for a management host other than `enterpriseenrollment.acme.example` |

Approval checks the TXT record before it activates `tenant.domain`, so a tenant
can't claim a domain it doesn't control.

To use a dedicated management hostname, set `tenant.management_host`:

```yaml
tenant:
  domain: acme.example
  management_host: enterpriseenrollment.acme.example
```

The management host must be `tenant.domain` or a subdomain of it, so the one
check covers both. `enterpriseenrollment.<domain>` is the recommended value. It
serves Windows discovery and device traffic from one hostname and one
certificate.

Changing `management_host` is risky. Apple devices keep their old URL. When
enrolled devices would be affected, approval warns you, and you need `--force`
to go ahead.

On a server for one organisation, you can skip the TXT check for its domain:

```bash
MATTRAX_TRUSTED_DOMAINS=acme.example
```

Only trust a domain you own. On a server with other tenants, any tenant could
claim a trusted domain without proof.

### Checking and connecting domains

- `mttx domains` shows the records for `tenant.domain` and whether DNS matches
  them. Pass a domain, and `--management-host <host>`, to check records before
  you deploy.
- `mttx domains connect` opens a Domain Connect link for a DNS provider that
  supports it, so the provider adds the records once you confirm. Otherwise it
  explains which records to add by hand. See the
  [Domain Connect templates](https://github.com/mattrax/Mattrax/tree/main/apps/mattrax/domain-connect).
- The **Domains** card on the tenant overview in the web UI shows the same
  records, with copy buttons and their status. It offers **Set up with** when the
  DNS provider supports Domain Connect.

### Caddy

Caddy gets and renews certificates itself. With one organisation and fixed
hostnames, list them in the site:

```text
mdm.example.com, enterpriseenrollment.example.com {
	reverse_proxy mattrax:9005
}
```

For many tenants, each with its own hostnames, use on-demand TLS. Caddy then
asks Mattrax before it issues each certificate:

```text
{
	on_demand_tls {
		ask http://mattrax:9005/.well-known/mattrax-tls
	}
}

https:// {
	tls {
		on_demand
	}
	reverse_proxy mattrax:9005
}
```

Caddy calls `GET /.well-known/mattrax-tls?domain=<host>`. Mattrax answers `200`
for a host it serves: the public URL, the default management host of a tenant
when `MATTRAX_MANAGEMENT_URL` is set, a tenant's `management_host`, or
`enterpriseenrollment.<domain>` for a tenant's `tenant.domain`. For any other
host it answers `404`, and Caddy doesn't issue a certificate. The answer has no
body.

### nginx, Traefik and CDNs

- **nginx** doesn't issue certificates on demand, so list every hostname in the
  certificate. Set `proxy_set_header Host $host;`. Otherwise nginx sends the
  upstream's name instead.
- **Traefik** forwards the `Host` header by default. Give each hostname a router
  rule, so that it gets a certificate.
- **CDNs** must forward the `Host` header to Mattrax, and include `Host` in the
  cache key, so that a response for one hostname is never served on another.
  Don't cache anything under `/mdm/` or `/EnrollmentServer/`. To record the right client address behind a CDN, see [Client addresses behind a proxy](#client-addresses-behind-a-proxy).

### Windows

Windows looks for the server at
`https://enterpriseenrollment.<domain>/EnrollmentServer/Discovery.svc`, using the
domain of the user's email address. Mattrax answers discovery for every tenant
domain set up as above, on a certificate from a public certificate authority.

Windows enrollment itself isn't available yet (see [Windows](./management/windows.md)).
Discovery answers, but devices are told that Windows enrollment isn't available
yet.

Entra ID's MDM discovery URL can point directly at
`https://<management host>/EnrollmentServer/Discovery.svc`. Microsoft has announced
changes to CNAME-based discovery for Intune, so check its current guidance before
you rely on the `enterpriseenrollment` CNAME alone.
## Configuration

Server settings come only from environment variables. There is no server config
file, and `mattrax serve` takes no arguments. A `.env` file in the working
directory or a parent is loaded first, and variables already set win. Tenant
configuration (`mattrax.yaml`) is separate: it's your tenant's desired state,
and never holds server settings.

| Variable | Default | Notes |
| --- | --- | --- |
| `MATTRAX_PUBLIC_URL` | Debug: `http://localhost:9005`. Release: required. | The public origin. See [Run the container](#run-the-container). |
| `MATTRAX_MANAGEMENT_URL` | Unset: tenants use `MATTRAX_PUBLIC_URL`. | A template for each tenant's own management origin, such as `https://{tenant}.mdm.example.com`. See [Domains and TLS](#domains-and-tls). |
| `MATTRAX_DOMAIN_TARGET` | The host of `MATTRAX_PUBLIC_URL`. | The hostname tenants point their custom hostnames at with a CNAME. |
| `MATTRAX_TRUSTED_DOMAINS` | Unset. | Comma-separated domains you vouch for. A tenant whose `tenant.domain` is one of them skips the `_mattrax` TXT check. For single-organisation servers. |
| `MATTRAX_TRUSTED_PROXIES` | Unset: the connecting address is the client, and no forwarding headers are believed. | Comma-separated IP addresses and CIDR ranges of the proxies and CDNs in front of Mattrax. See [Client addresses behind a proxy](#client-addresses-behind-a-proxy). |
| `MATTRAX_CLIENT_LOCATION_HEADERS` | Unset: no location is recorded. | Headers a trusted proxy sets with the client's location, as `country=<header>,region=<header>,city=<header>`. Only the headers you name are read. Used by the [audit log](./management/audit-log.md). |
| `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` | |
| `MATTRAX_DATA_DIR` | Debug: `<crate>/data`. Release: `/opt/mattrax`. | Holds the development secret key and the local defaults below. |
| `MATTRAX_DATABASE_URL` | `sqlite://<data-dir>/mattrax.db` | `sqlite://` or `mysql://` |
| `MATTRAX_STORAGE_URL` | `fs://<data-dir>/storage` | `s3://`, `http(s)://` or `fs://` |
| `MATTRAX_SECRET_KEY` | Debug: generated at `<data-dir>/secret.key`. Release: required. | Base64 of 32 bytes, or `@/path`. |
| `MATTRAX_RESTART_STATE_DIR` | `<data-dir>/run` | When `<data-dir>/run` is too long for a Unix control socket, defaults to a short hashed directory under the OS temp directory. Keep an explicit path short, for example `/opt/mattrax/run`. |
| `MATTRAX_SERVICES` | `on` | `off` disables Cloud Services. |
| `MATTRAX_APNS_URL` | Apple production | For testing only. |
| `MATTRAX_ANALYTICS` | `off` | `on` loads PostHog web analytics in the web UI through the server's own proxy. Mattrax Cloud sets it. |
| `MATTRAX_TENANT_CREATORS` | Required. | Who may create tenants. See [Creating tenants](#creating-tenants). |
| `AWS_*`, `OTEL_*`, `RUST_LOG` | | Standard variables, read by their libraries. |

Every value is a flat string. `MATTRAX_SECRET_KEY` accepts `@/path`, which
reads the value from a file. That's how systemd credentials and Docker or Kubernetes secrets can be
mounted without putting them in the environment. Use `-e` or `--env-file` with
Docker. Mattrax Cloud uses a systemd `EnvironmentFile`.

The Cloud Services URL is always `https://mattrax.app`. Debug builds read
`MATTRAX_SERVICES_URL` for local development. A release build with it set
refuses to start, and `MATTRAX_SERVICES_URL=off` is refused with a message to
use `MATTRAX_SERVICES=off`. `mttx` follows the same rule. Debug builds also read `MATTRAX_UNSAFE_EGRESS=on`,
which lets tenant identity providers be reached over http and on private addresses,
for a local Keycloak. A release build refuses it.

`MATTRAX_SECRET_KEY` must stay stable. It encrypts secrets, certificate keys and
the [server key](#server-key) at rest. Losing it means re-entering every secret,
and the server reappears to Cloud Services as a new server.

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

Creating a tenant needs the server's setup secret, or a creation grant: a
short-lived token Cloud Services signs for a Mattrax account.
`MATTRAX_TENANT_CREATORS` lists who may create tenants, separated by commas, or
is `none`:

| Entry | Meaning |
| --- | --- |
| `secret:<sha256 hex>` | A setup secret's hash. `mttx setup-secret` makes a random secret, prints it once and prints this value; nothing is stored on your machine and the server keeps only the hash. Whoever holds the secret can create tenants with `mttx init --secret <secret>` (or `MATTRAX_SETUP_SECRET`), or in the web UI when signed in with a Mattrax account. |
| `services` | Any Mattrax account can create tenants through Cloud Services. Mattrax Cloud sets this. |
| `mattrax:email=<email>` | The Mattrax account with this verified email can create tenants through Cloud Services. Compared ignoring case. |
| `mattrax:email_domain=<domain>` | Mattrax accounts with a verified email at this domain can create tenants through Cloud Services. |
| `mattrax:subject=<sub>` | The Mattrax account with this subject can create tenants through Cloud Services. |
| `none` | Tenant creation is off. Can't be combined with other entries. |

The variable is required: the server doesn't start when it's unset or empty.
`services` and `mattrax:` entries need Cloud Services on. With `none`, creating a
tenant is refused with `403 tenant-creation-off`.

`GET /api/v1/health` reports the setting as `tenant_creation`: `services` (creation
grants are accepted for some Mattrax account), `any_account` (for every one) and
`secret` (a setup secret is listed). Creation is off when `services` and `secret`
are both false.

Cloud Services issues a creation grant to any signed-in Mattrax account; your
server decides. A grant for an account the variable doesn't allow is refused
with `403 creator-not-allowed`, and `mttx init` and the web UI say which entry
to add. A tenant created with the setup secret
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
- **Periodic work runs once.** Background jobs, such as purges, take a lease
  in the database. Only one replica runs each job per period.
- **Each replica connects to Cloud Services.** Every replica keeps its own
  connection, so any of them can serve a request that needs Cloud Services.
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
| `mattrax.app`                                           | 443  | Cloud Services is on. The server's connection, Mattrax SSO and certificate signing |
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

## Client addresses behind a proxy

Mattrax records each request's client address and location in the [audit log](./management/audit-log.md). Behind a reverse proxy or CDN, every connection comes from the proxy, so Mattrax needs to know which proxies to trust.

Set `MATTRAX_TRUSTED_PROXIES` to the addresses or CIDR ranges your proxies connect from. For a request from one of them, Mattrax reads the client from `Forwarded`, or else `X-Forwarded-For`, and reads the location from the headers you name in `MATTRAX_CLIENT_LOCATION_HEADERS`. A request from any other address is taken at face value, and its forwarding and location headers are ignored. A client can't claim to be somewhere else by sending its own headers.

- **Only list proxies you run, or a CDN's published ranges.** Anyone connecting from a listed address can set these headers.
- **Make the proxy append the address it sees.** Otherwise a client can send its own `X-Forwarded-For`. nginx's `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;` and Caddy's `reverse_proxy` both append.
- **Mattrax reads `X-Forwarded-For` and `Forwarded`.** It doesn't read `CF-Connecting-IP` or `True-Client-IP`. A proxy that sets only those needs to add `X-Forwarded-For` too.
- **A value that isn't an IP address or range stops the server from starting.**

For a proxy on the same machine, such as Caddy in front of Mattrax, list its loopback address:

```sh
MATTRAX_TRUSTED_PROXIES=127.0.0.1
```

### Cloudflare

Cloudflare connects to your origin from its own addresses and sets `X-Forwarded-For` to the visitor's address. It sets the visitor's country in `CF-IPCountry`, but no region or city, so only the country is recorded.

```sh
MATTRAX_TRUSTED_PROXIES=<Cloudflare's IPv4 and IPv6 ranges, from https://www.cloudflare.com/ips/>
MATTRAX_CLIENT_LOCATION_HEADERS=country=CF-IPCountry
```

If another proxy, such as Caddy, sits between Cloudflare and Mattrax, list that proxy's address as well.

### CloudFront

CloudFront connects to your origin from its edge servers and adds the viewer's address to `X-Forwarded-For`. It sends the viewer's location in `CloudFront-Viewer-*` headers. Add those headers to the origin request policy, or CloudFront won't forward them.

```sh
MATTRAX_TRUSTED_PROXIES=<CloudFront's ranges: the CLOUDFRONT service in https://ip-ranges.amazonaws.com/ip-ranges.json>
MATTRAX_CLIENT_LOCATION_HEADERS=country=CloudFront-Viewer-Country,region=CloudFront-Viewer-Country-Region,city=CloudFront-Viewer-City
```

Only the CloudFront edge addresses are listed. A client that connects to your origin directly isn't trusted, so its headers are ignored.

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
It's on by default (`MATTRAX_SERVICES=on`). A server uses it for:

- **Apple vendor signing.** Mattrax holds an Apple MDM vendor key and signs your
  tenant's push certificate requests with it. Your APNs private key is generated
  on your server and never leaves it. Services only sees the certificate request.
- **Mattrax SSO.** Mattrax accounts sign in to your tenants through Mattrax SSO,
  if their access entries use `provider: mattrax`.
- **Tenants on mattrax.app.** Each Mattrax account sees the tenants it has
  access to on the servers it signs in to, and can create tenants on servers
  that allow it.

Pushes still go straight from your server to Apple, and device traffic never
passes through Services. If Services is down, the request that needed it fails
with "Mattrax Cloud Services is having an issue, try again". Nothing is queued.

### The connection

Each replica keeps one outbound WebSocket to
`wss://mattrax.app/services/connect`. Nothing connects in to your server, so the
only firewall rule it needs is outbound port 443 to mattrax.app. If the
connection drops, the replica reconnects with backoff.

On connecting, the server proves its [server key](#server-key) and tells
Cloud Services its public URL and version. It sends no tenant list. Cloud
Services answers with the server's Mattrax SSO client secret, which the replica
keeps in memory. Until a replica has connected once, Mattrax SSO sign-ins on it
fail with "Mattrax Cloud Services is having an issue, try again".

The server key is the server's Mattrax SSO client: its key ID is the client ID
and the audience of every Mattrax SSO ID token issued to it, and sign-ins
redirect back only to the public URL its connection announced. Cloud Services
issues every Mattrax SSO ID token, so when it issues one to your server key it
remembers that the account signs in there. When the account opens mattrax.app,
Cloud Services asks that key, over its connection, which tenants the account has
access to at that moment. The server answers from each tenant's access, as if
the account had signed in through `provider: mattrax`, with the tenant's ID,
name and the account's permissions. A key that isn't connected is listed as
offline, with no tenants. The public URL is shown only as a label, beside a
short form of the key ID, so another server announcing your URL is never asked
about your accounts.

#### Keep the clock right

The connection proof is signed with the current time, and Cloud Services
refuses an upgrade signed more than 5 minutes from its own time with `401`.
The server logs the refusal and asks you to check its clock. Run NTP (for
example `chrony` or `systemd-timesyncd`) on the host so the clock stays
within 5 minutes of real time.

Cloud Services never stores or evaluates `tenant.access`, and nothing it sends
changes access on your server. When a tenant is purged, the server tells Cloud
Services so it can cancel the tenant's subscription.

### Server key

Each server has one ML-DSA-65 server key. It's generated on first use and stored
in the database, encrypted with `MATTRAX_SECRET_KEY`. Its key ID
(`sha256:...`) identifies the server to Cloud Services, and a tenant there is
identified by the server key and the tenant ID. `GET /api/v1/health` reports it
as `services.key_id`.

Losing the database or `MATTRAX_SECRET_KEY` loses the server key. The server
then reappears to Cloud Services as a new server. Back up both.

### Create the APNs certificate

```bash
mttx apple apns setup
```

The server generates the APNs key and certificate request and sends it over its
connection to Services to vendor-sign. The plist is written in one step. Upload
the signed request at <https://identity.apple.com/pushcert>, then import the
certificate Apple gives you. See [Apple](./management/apple.md#push-certificate)
for the full flow and yearly renewal.

If the replica that took the request isn't connected to Services, the server
answers `503 services-unavailable`. Try again. If Services can't sign the
request, nothing is stored, and the command fails with the error.

### Day to day

| Command                 | Does                                                                                                  |
| ----------------------- | ----------------------------------------------------------------------------------------------------- |
| `mttx services status`  | Shows the connection state, the server key ID, the tenant's active devices and, on Mattrax Cloud, its device allowance. |
| `mttx tenant show`      | Shows the tenant, its Cloud Services state and active devices, the enrollment URL and any warnings.  |

Self-hosted tenants aren't billed yet, and Cloud Services never limits their devices.

### Move to a new server

The server key is in the database. Move the database, keep the same
`MATTRAX_SECRET_KEY` and the server keeps its identity. Set the new
`MATTRAX_PUBLIC_URL`, and the next connection tells Services the new URL, which
Mattrax SSO then redirects to.
Without the database, the new server has a new key, and Cloud Services sees it
as a new server.

## Without Mattrax Cloud Services

Set `MATTRAX_SERVICES=off` and the server never contacts mattrax.app. Each
tenant signs in through its own provider, and you take on the one job Services
would have done: the Apple push certificate.

Here is the setup, start to finish:

1. Make a setup secret with `mttx setup-secret`, then start the
   container with `MATTRAX_SERVICES=off`, your public URL, a secret key,
   and the `MATTRAX_TENANT_CREATORS` entry it printed:

   ```bash
   docker run -d --name mattrax \
     -p 9005:9005 \
     -v mattrax-data:/opt/mattrax \
     -e MATTRAX_PUBLIC_URL="https://mdm.example.com" \
     -e MATTRAX_SECRET_KEY="$(openssl rand -base64 32)" \
     -e MATTRAX_SERVICES=off \
     -e MATTRAX_TENANT_CREATORS="secret:<hash from mttx setup-secret>" \
     ghcr.io/mattrax/mattrax:latest
   ```

2. Register the server in your identity provider using the URLs under
   [Sign-in](#sign-in). Assign the people who should be able to sign in.
3. From an empty directory, run
   `mttx init --server https://mdm.example.com --secret <setup secret>`.
   Give the tenant a name, your identity provider and its first administrator.
   The tenant is created at once.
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

`mttx apple apns setup` needs Cloud Services, so it doesn't work here. Use
`import` instead.
Expiry warnings still appear in `mttx apple apns status`, `mttx validate`,
`mttx deployment create` and the dashboard. The server doesn't send email, so
keep your own reminder. Renew the push certificate with the same Apple ID and
topic. A topic change forces every device to re-enroll.

If you don't manage Apple devices, skip this section. Windows and Android need
nothing from Services.

## Mattrax Cloud (hosted)

This section is only for running Mattrax Cloud, the hosted service. A
self-hosted server doesn't need it.

Mattrax Cloud runs the same binary and code paths as a self-hosted server, with
no special mode. Its tenants are hosted because its server key ID is listed in
the Services Worker's `HOSTED_SERVER_KEYS`, a JSON array. Hosted tenants are
billed per device. A hosted tenant without a live subscription may have
`FREE_DEVICES` active devices (a Services Worker setting, 5 by default).

The server reports each tenant's active devices to Cloud Services after a new
device and hourly. Cloud Services answers the tenant's allowance: how many devices
it may have (no limit while it has a live subscription), its free devices, and how long
the answer is valid (an hour without a subscription, until the end of the billing
period with one). The server stores it on the tenant and enforces it itself. It
admits a new device while the tenant has fewer devices than allowed and the
allowance is valid. Otherwise it asks Cloud Services first, so a new subscription
counts at once. If Cloud Services can't answer, a valid allowance still holds, an
expired one falls back to the free devices, and a tenant with no allowance yet
admits no new device. Refused devices get `device-limit-reached`. Re-enrolling a
device that's already active is allowed.

| Setting        | Environment variable   | Required |
| -------------- | ---------------------- | -------- |
| Public origin  | `MATTRAX_PUBLIC_URL`   | Yes      |
| Secret key     | `MATTRAX_SECRET_KEY`   | Yes      |
| Web analytics  | `MATTRAX_ANALYTICS=on` | Yes      |
| Tenant creators | `MATTRAX_TENANT_CREATORS=services` | Yes |

To find the key ID for `HOSTED_SERVER_KEYS`, read `services.key_id` from
`GET /api/v1/health`, or run `mttx services status`. Mattrax Cloud must never
lose its server key. Its tenants' Stripe customers are found by it, so a new key would leave
every hosted tenant without its billing.

Mattrax Cloud doesn't use Amazon SES, a mail server or a sign-in code. There's no
email to configure.

## Zero-downtime restarts

`mattrax serve` uses `ruse-restart`: the active process owns the public
listener and passes a duplicate to a new process over a Unix socket. Start the
new binary with the same `MATTRAX_LISTEN_ADDR` and `MATTRAX_RESTART_STATE_DIR`
while the old one runs. The old process keeps serving until the new process is
ready, then drains and exits. When `MATTRAX_RESTART_STATE_DIR` is unset and
`<data-dir>/run` is too long for a Unix control socket, the server uses a short
hashed directory under the OS temp directory derived from `MATTRAX_DATA_DIR`.
Keep an explicit state directory short, for example `/opt/mattrax/run`, because
it holds a Unix control socket. Make it writable by the server user with mode `0700`.

SQLite uses WAL and a busy timeout, so the overlapping old and new processes
can share the database during a handoff.