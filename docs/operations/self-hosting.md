# Self-hosting

Mattrax ships as one Node container. It runs the same two entry points as the
hosted deployment — the dashboard (Solid SSR) and the API/MDM runtime — in one
process. `/api`, `/mdm` and `/scim` go to the API; every other request goes to
the dashboard, which serves the built client assets and renders pages.

The Node entry uses Effect for the shared application runtime: the same routes,
auth, MDM handlers and scheduled jobs as the Cloudflare Worker. Platform
bindings become Node adapters: MySQL over `mysql2` (no Hyperdrive), object
storage on the `/data` volume (no R2), and SMTP for email (no Cloudflare Email
binding). The process owns the cron clock that Cloudflare normally provides.

Nothing is bundled or transpiled at boot. The image contains the prebuilt API
and dashboard bundles, and database migrations run automatically before the
first request is served.

## Published image

Released images live in the GitHub Container Registry, and that is what
`apps/docker/docker-compose.yml` pulls:

```bash
docker pull ghcr.io/mattrax/mattrax:latest
```

- `ghcr.io/mattrax/mattrax:<version>` is an immutable release tag. Pin it on a
  deployment that should not change until an operator upgrades it. A published
  version tag is never moved: re-running a release with different bytes fails
  instead of replacing it.
- `ghcr.io/mattrax/mattrax:latest` follows the newest stable release and only
  moves forward, so re-cutting an older version never rolls it back. Pre-release
  versions such as `1.4.0-rc.1` are published under their own tag and never move
  `latest`.

Pulling needs no registry credentials once the package is public. GHCR creates
a package private by default, so an organisation owner flips its visibility once
under the package settings after the first release. If a host cannot pull
anonymously, `docker login ghcr.io` with a token that has `read:packages`.

Images are built for `linux/amd64`; on an ARM host (an Apple Silicon machine or
an arm64 VPS) Docker runs them under emulation.

`.github/workflows/release.yml` is the only publisher. A `v*` tag, or a manual
`workflow_dispatch` that names the version, builds `apps/docker/Dockerfile`,
runs the compose smoke test against the pushed digest, and only then creates the
version tags. Pull requests never run it. Every image carries a BuildKit
provenance attestation and an SPDX SBOM:

```bash
docker buildx imagetools inspect ghcr.io/mattrax/mattrax:latest
```

### What the image contains

- The API and MDM runtime plus the dashboard SSR server, in one process on port
  `8080`. The bundles are prebuilt; nothing is compiled at boot.
- The client assets, including this documentation at `/docs/`, and
  `/sitemap.xml`/`/robots.txt` for the deployment's own origin rather than a
  hosted one.
- The Drizzle migrations, applied automatically before the first request.
- The production-only `node_modules` the host process needs for the migration
  runner and its MySQL client.

The runtime stage is based on [Distroless](https://github.com/GoogleContainerTools/distroless)
(Debian 12). It contains the Node runtime, glibc/libstdc++, CA certificates,
timezone data, the prebuilt bundles and the host process. It deliberately has
no shell, `npm` or package manager, so `docker exec <container> sh` will fail.
Use `docker logs` for diagnostics, or run a Node one-liner with
`docker exec <container> /usr/local/bin/node -e '...'`.

The process runs as the unprivileged `node` user (UID/GID 1000), and `/data` is
owned by that ID. The native `node` binary is stripped of debug symbols at build
time; JavaScript stack traces are unaffected, but native crash traces will not
contain symbol names.

### What the image does not contain

- **Secrets.** `AUTH_SECRET`, database and SMTP credentials,
  `MATTRAX_LICENSE_KEY`, Apple signing material and vendor certificates are read
  from the environment at start. None is baked into a layer, and the build
  context excludes local `.env` files.
- **State.** MySQL is external, and tenant files, app packages and backups live
  on the `/data` volume. A container started without that volume begins empty.
- **Platform.** There is no shell, package manager, TLS certificate or reverse
  proxy; TLS and device-certificate verification are the operator's job.

## Requirements

- Docker 24 or newer, on a `linux/amd64` host (or emulation).
- A MySQL 26.10 database. `apps/docker/docker-compose.yml` starts one next to the app.
  Device text search needs InnoDB FULLTEXT with the `ngram` parser and
  `ngram_token_size=2` (the compose file pins it); MySQL-compatible proxies
  without FULLTEXT (for example PlanetScale/Vitess) are unsupported. The
  setting is read at server start, so recreate the container rather than
  changing it live.
- An HTTPS reverse proxy in front of the container. `ORIGIN` must be `https://`,
  because WebAuthn passkeys and email magic links require a secure origin.

## Quick start

```bash
export ORIGIN=https://mdm.example.com
export AUTH_SECRET="$(openssl rand -base64 32)"

docker compose -f apps/docker/docker-compose.yml pull
docker compose -f apps/docker/docker-compose.yml up -d
```

This installs `latest`. Pin a specific release once you have chosen one (see
[Version pinning and upgrades](#version-pinning-and-upgrades)); a network that
cannot reach GHCR can build from source instead
([Building from source](#building-from-source)).

The first start applies the database migrations and creates the `mattrax-data`
volume. Check it with `curl http://127.0.0.1:8080/api/ready` or
`docker compose -f apps/docker/docker-compose.yml ps`.

## Reverse proxy

TLS is terminated by a reverse proxy in front of port `8080`. Compose publishes
the backend on `127.0.0.1` by default, so a proxy on the same host can reach it
without exposing it to other networks. If the proxy runs on another host, set
`MATTRAX_BIND_ADDRESS` to a private host interface and restrict that interface
with a firewall; do not publish it on a public address.

The following Caddyfile configures Caddy v2 to terminate TLS, verify any
presented device certificate, and forward the certificate's SHA-256
fingerprint. It is highlighted as nginx because the docs bundle has no Caddy
grammar:

```nginx
mdm.example.com {
	tls {
		client_auth {
			# Browsers may connect without a client certificate. Any certificate
			# a device presents must verify against the device CA.
			mode verify_if_given
			trust_pool file /path/to/apple-ca-bundle.pem /path/to/tenant-scep-ca-bundle.pem
		}
	}

	# Apple, Windows and Android clients talk to /mdm/* on the same host.
	request_body {
		max_size 64MB
	}

	reverse_proxy 127.0.0.1:8080 {
		header_up Host {host}
		# Overwrite rather than append: a caller-supplied chain would let the
		# client choose its own rate-limit key.
		header_up X-Forwarded-For {remote_host}
		header_up X-Real-IP {remote_host}
		header_up -Cf-Connecting-Ip
		header_up X-Forwarded-Proto https

		# header_up replaces caller values with fields from the verified TLS
		# handshake. The fingerprint placeholder is SHA-256, not SHA-1.
		header_up x-device-identity-certificate {tls_client_subject}
		header_up x-device-identity-certificate-serial {tls_client_serial}
		header_up x-device-identity-certificate-sha256 {tls_client_fingerprint}
		header_up x-device-identity-certificate-der-base64 {tls_client_certificate_der_base64}
	}
}
```

Stock nginx `$ssl_client_fingerprint` is SHA-1 and must not be sent as
`x-device-identity-certificate-sha256`. Use Caddy as above, or configure another
proxy to compute SHA-256 over the verified client certificate's DER encoding.

### Device CA bundle

`apple-ca-bundle.pem` contains the Apple trust roots. The second file must contain
every tenant SCEP CA that signs Windows identities, plus retired anchors still
inside their overlap window. Windows WSTEP enrollment uses the tenant's SCEP CA;
Mattrax creates it on first use, rotates it automatically 400 days before expiry,
and supports manual rotation and import. The current certificate is stored in
`scep_ca`. Rotation writes the predecessor to `scep_ca_trust` with a
`trust_until` deadline so existing devices can keep checking in until they renew.

Regenerate `tenant-scep-ca-bundle.pem` after a tenant CA is created, rotated or
imported, and on a schedule after daily maintenance. Add a new current CA before
its first Windows management check-in, and retain retired anchors until
`trust_until` passes. The following MySQL query produces the complete PEM bundle;
run it on the database host, then validate the bundle, replace it atomically,
and reload Caddy:

```bash
set -euo pipefail

live=/path/to/tenant-scep-ca-bundle.pem
bundle=$(mktemp /path/to/.tenant-scep-ca-bundle.pem.XXXXXX)
previous=$(mktemp /path/to/.tenant-scep-ca-bundle.pem.previous.XXXXXX)
trap 'rm -f "$bundle" "$previous"' EXIT
had_previous=0
if [[ -f "$live" ]]; then
  cp -p "$live" "$previous"
  had_previous=1
fi

docker compose -f apps/docker/docker-compose.yml exec -T mysql \
  sh -c 'mysql --batch --raw --skip-column-names -umattrax -p"$MYSQL_PASSWORD" mattrax -e "
    SELECT cert_pem FROM scep_ca
    UNION
    SELECT cert_pem FROM scep_ca_trust
    WHERE trust_until > UTC_TIMESTAMP();
  "' > "$bundle"

openssl crl2pkcs7 -nocrl -certfile "$bundle" |
  openssl pkcs7 -print_certs -noout >/dev/null
chmod 0644 "$bundle"
mv -f "$bundle" "$live"

if ! caddy reload --config /etc/caddy/Caddyfile; then
  if (( had_previous )); then
    mv -f "$previous" "$live"
    caddy reload --config /etc/caddy/Caddyfile || true
  else
    rm -f "$live"
  fi
  echo "Caddy reload failed; previous CA bundle restored." >&2
  exit 1
fi
```

The script exits on a failed query or certificate validation before replacing the
live bundle. If Caddy rejects the new bundle, it restores the previous file and
attempts to reload it before exiting nonzero.

For an external MySQL database, replace the `docker compose exec` command with a
mysql client invocation on the database host. Use a protected option file rather
than a password on the command line:

```bash
mysql --defaults-extra-file=/secure/mattrax-ca-export.cnf \
  --batch --raw --skip-column-names mattrax -e '
    SELECT cert_pem FROM scep_ca
    UNION
    SELECT cert_pem FROM scep_ca_trust
    WHERE trust_until > UTC_TIMESTAMP();
  ' > "$bundle"
```

Keep the same validation, atomic replacement and rollback steps for either
database. Caddy loads trust-pool files when the configuration is adapted, so a
file change alone is not enough; reload after every update. An Apple-only pool
rejects Windows client certificates. Android management requests do not present
an mTLS client certificate and continue through `verify_if_given` without
identity headers.

Set `TRUST_DEVICE_IDENTITY_HEADERS=1` **only** when the proxy verifies device
certificates and overwrites the headers as above. Also set
`TRUSTED_DEVICE_IDENTITY_PEERS` to the comma-separated numeric IPv4/IPv6
addresses of the proxy as seen by the container. For a host-side Caddy example,
loopback is typical; some Docker bridge setups present the private gateway
instead, so configure the address the container actually observes. For a proxy
on another host, use its stable private address. Startup fails when
trusted-header mode is enabled without this allowlist.

The API compares the allowlist with the actual Node socket peer, not with
`X-Forwarded-For` or any caller-supplied header. It strips all incoming identity
headers, including `x-device-identity-certificate-der-base64`, and restores them
only for an allowlisted peer. Caddy's `{tls_client_certificate_der_base64}`
placeholder supplies the verified leaf certificate as plain base64 DER; the
Cloudflare boundary converts its verified RFC 9440 leaf into the same header.
The Windows request context exposes the rebuilt value as
`identityCertificateDerBase64`. The verified certificate must include a CN and a
serial; an incomplete bundle is discarded rather than allowing tenant routing by
OU alone. For Apple MDM, forwarding the verified SHA-256 fingerprint is mandatory.
Serial-only fallback is no longer valid. Exposing the container without a
verifying, overwriting proxy would otherwise let a caller claim any tenant by
setting the certificate OU.

Global proxy trust is not tenant authorization. The Windows backend parses the
forwarded DER certificate, derives its issuer fingerprint, and compares that
fingerprint with the asserted tenant's current and still-trusted retired SCEP CAs
before accepting the certificate identity or serial. A valid certificate issued
by Tenant A therefore cannot authenticate a request that asserts Tenant B, even
though both CAs are present in the proxy's global trust pool.

Apple signs MDM check-ins with the SCEP identity certificate and sends its subject
distinguished name in the TLS handshake. The tenant is the `OU` in that subject.
Caddy's `{tls_client_subject}` placeholder supplies that DN, and
`{tls_client_fingerprint}` supplies the mandatory SHA-256 fingerprint. A proxy
that cannot forward the verified SHA-256 fingerprint cannot serve Apple MDM
traffic.

The container serves plain HTTP because TLS is the proxy's job. Set
`TRUSTED_ORIGINS` when the dashboard and API are served from different origins.
Set `TRUST_PROXY_HEADERS=1` when the proxy overwrites `X-Forwarded-For` as shown:
rate limits then key on the client address, and the device/MDM audit events store
the same verified address. Without the opt-in neither trusts a forwarded header,
so the audit `ip` column stays null rather than recording a caller-chosen value.

## Version pinning and upgrades

`MATTRAX_VERSION` selects the image tag and defaults to `latest`. Pinning a
published release makes a restart predictable:

```bash
# Substitute a published release tag (without the leading v), from the GitHub
# releases page or the registry.
export MATTRAX_VERSION=<version>
docker compose -f apps/docker/docker-compose.yml pull
docker compose -f apps/docker/docker-compose.yml up -d
```

Run `pull` explicitly: `up` reuses a `latest` image that is already present, so
it would not fetch a newer stable release. Migrations are applied on start; the
migration runner records the same `__drizzle_migrations` rows as
`drizzle-kit`, so switching between the container and `pnpm db:migrate` is safe.
Migrations are forward-only, so take a database dump and a `mattrax-data`
backup before a version jump: rolling back to an older image may need that
backup rather than only re-pinning `MATTRAX_VERSION`.

Settings → About shows the release the container reports and, unless the
deployment is hosted, a `Check for updates` button. The check reads
`server-channels/latest.json` from the project's GitHub releases. It only
compares versions: pulling the image and restarting stays a deliberate
operator action. An installation without outbound access simply reports
"Could not check for updates"; it is not an error. Set `GITHUB_TOKEN` to a
read-only token if anonymous GitHub requests are rate limited.

The channel asset is created by the first stable `vX.Y.Z` release, or by a
`workflow_dispatch` release whose version is the newest stable one. Before
that first publication the About check reports "Could not check for updates";
there is no separate seeding step.

### Breaking change: hosted services endpoints

`APNS_RELAY_URL` and `MATTRAX_BILLING_URL` are no longer read. Remove them,
and the old separate relay secret, from the container environment. Billing
always uses `https://services.mattrax.app`, and a custom billing endpoint is
no longer supported. APNs pushes do not use the hosted relay: the Node process
connects to Apple directly with each tenant's certificate (see
[Apple push](#apple-push)).

## Building from source

The compose file is pull-based by default. A checkout can build the same
Dockerfile instead by layering the build override, which adds the `build`
stanza and tags the result `mattrax-selfhost:local`:

```bash
export ORIGIN=https://mdm.example.com
export AUTH_SECRET="$(openssl rand -base64 32)"

docker compose -f apps/docker/docker-compose.yml \
  -f apps/docker/docker-compose.build.yml up -d --build
```

The override ignores `MATTRAX_VERSION`, so a local build cannot overwrite a
release tag in the local image store. This is the path for contributors,
unreleased commits and air-gapped installs that import the source rather than
pull from GHCR.

`pnpm build:image` builds just the image with zstd layers at level 3 and forces
recompression of any layer that arrived as gzip. containerd 2.x reads zstd, and
a new node unpacks zstd layers faster than gzip; Kubernetes clusters that still
run an older runtime should use a plain `docker build` instead.

The Dockerfile also prunes the deployed `node_modules` (type declarations,
source maps, readmes, changelogs, tests and examples) in the same layer as the
production install. Docker layers are additive, so cleaning in a later `RUN`
would ship the files twice. Licences are kept.

## Configuration

| Variable                        | Required   | Purpose                                                                                         |
| ------------------------------- | ---------- | ----------------------------------------------------------------------------------------------- |
| `ORIGIN`                        | yes        | Canonical public HTTPS URL. WebAuthn relying party and link generator.                          |
| `AUTH_SECRET`                   | yes        | At least 32 bytes. Signs sessions and seals APNs, SCEP and webhook secrets.                     |
| `DATABASE_URL`                  | yes        | MySQL connection string, e.g. `mysql://user:pass@mysql:3306/mattrax`.                           |
| `TRUST_DEVICE_IDENTITY_HEADERS` | no         | Set to `1` when a TLS proxy forwards verified device certificates.                              |
| `TRUSTED_DEVICE_IDENTITY_PEERS` | with trust | Comma-separated numeric proxy addresses allowed to supply device identity.                      |
| `TRUST_PROXY_HEADERS`           | no         | Set to `1` when the proxy overwrites `X-Forwarded-For`; used for rate limits and audit IPs.     |
| `MATTRAX_EDGE`                  | no         | `cloudfront` opts in to the CloudFront adapter; leave unset for a normal proxy.                 |
| `MATTRAX_EDGE_ORIGIN_SECRET`    | with edge  | At least 32 characters, matching the CloudFront origin custom header.                           |
| `MATTRAX_BIND_ADDRESS`          | no         | Compose host bind address; defaults to `127.0.0.1`. Use a private interface for a remote proxy. |
| `PORT`                          | no         | HTTP port inside the container. Defaults to `8080`.                                             |
| `DATA_DIR`                      | no         | Object storage and runtime state. Defaults to `/data`.                                          |
| `SKIP_MIGRATIONS`               | no         | Set to `1` to manage the schema from a separate job.                                            |
| `MAIL_TRANSPORT`                | no         | `smtp`; unset disables outbound email.                                                          |
| `MAIL_FROM`                     | with mail  | Verified sender, e.g. `Mattrax <notifications@example.com>`.                                    |
| `MATTRAX_VERSION`               | no         | Compose image tag. Defaults to `latest`; set a release version to pin.                          |
| `GITHUB_TOKEN`                  | no         | Read-only token for the release manifest. Optional; raises GitHub's anonymous rate limit.       |

Optional integrations use the same names as the hosted deployment. See
[Configuration](/operations/configuration) for the full list. Anything unset is
disabled rather than fatal: no Entra SSO, no Android management, no analytics,
and no Stripe billing. APNs needs only the tenant certificate uploaded in the
dashboard and outbound HTTPS to Apple.

### Apple push

The container sends Apple MDM wake-ups itself. For each push it opens an HTTP/2
connection to `api.push.apple.com:443`, presents the tenant's APNs certificate
and decrypted private key from the database, and closes the connection. Keys
are never cached between pushes, so two tenants cannot share a credential, and
no push token, certificate or private key leaves the deployment.

Requirements:

- An APNs certificate uploaded for each Apple tenant, as described in
  [Quick start](/getting-started/quick-start#2-configure-apns).
- Outbound HTTPS (TCP 443) from the container to `api.push.apple.com`. A proxy
  that performs TLS interception must trust Apple's gateway or allow this host
  through unmodified.
- Reverse-proxy and firewall rules that allow the container's DNS and outbound
  connections; nothing needs to reach the hosted services for push.

Bulk changes (policy, group, script or application edits) enqueue one bounded
push batch instead of holding the request open for every device. The queue is
in-process and best-effort: it drops work when its capacity is reached, and a
crash or shutdown past the 10-second deadline loses accepted work. Devices
still poll for commands, so a lost wake-up delays convergence; it does not lose
the configuration. The delivery panel records per-device success and failure
from the queued job, including invalid-token audits. Shutdown waits for queued
jobs only until the existing 10-second grace period ends; work that outlives it
is interrupted rather than promised to finish.

Each push opens its own HTTP/2 connection to Apple. A queued batch runs up to 12
pushes at once, and the queue runs up to 4 batches concurrently, so a large
fan-out can briefly open roughly 48 outbound connections to `api.push.apple.com`
(single-device actions open one). Size proxy connection limits accordingly.

### Email

Self-hosted deployments send mail directly over SMTP. Set the transport, a
verified sender and the server details:

| Variable             | Purpose                                                                     |
| -------------------- | --------------------------------------------------------------------------- |
| `MAIL_TRANSPORT`     | `smtp`.                                                                     |
| `MAIL_FROM`          | Sender address, e.g. `Mattrax <notifications@example.com>`.                 |
| `MAIL_SMTP_HOST`     | SMTP server hostname, e.g. `smtp.example.com`.                              |
| `MAIL_SMTP_PORT`     | Port. Defaults to 587, or 465 when `MAIL_SMTP_SECURE` is on.                |
| `MAIL_SMTP_SECURE`   | `true` connects with implicit TLS; otherwise STARTTLS is used when offered. |
| `MAIL_SMTP_USER`     | Username for AUTH PLAIN/LOGIN, when the server requires it.                 |
| `MAIL_SMTP_PASSWORD` | Password for the same account.                                              |
| `MAIL_SMTP_HELO`     | EHLO name; defaults to the runtime hostname.                                |

```bash
MAIL_TRANSPORT=smtp
MAIL_FROM="Mattrax <notifications@example.com>"
MAIL_SMTP_HOST=smtp.example.com
MAIL_SMTP_PORT=587
MAIL_SMTP_USER=notifications@example.com
MAIL_SMTP_PASSWORD=...
```

The sender domain must be authorised by the SMTP server (SPF/DKIM/DMARC at the
provider). Use a monitored mailbox, not `no-reply@`: invitation and verification
replies should reach a person. The container talks to the SMTP server directly,
so there is no sidecar to run and no relay secret to manage.

Without a transport the container declares `MATTRAX_EMAIL_DISABLED=1`: readiness
reports `mailer: skipped` (degraded), verification requests fail with "This
deployment cannot send email", and invitations return their one-time link for the
administrator to copy. Nothing is written to the container log.

`DEV_MAILBOX` exposes messages over `GET /api/debug/emails` instead of sending
them. It only switches on for a loopback `ORIGIN`. To use it on a public host,
set `DEV_MAILBOX=true`, `DEV_MAILBOX_ALLOW_REMOTE=true` and a non-empty
`DEV_MAILBOX_SECRET`, then send that value in `x-dev-mailbox-secret`.

### Mattrax services and licensing

A self-hosted install owns its database, storage, email, TLS and Apple push.
The hosted services origin at `https://services.mattrax.app` is built into the
release (there is no endpoint to configure) and handles licence billing plus
optional vendor signing of APNs CSRs.

| Feature             | Configuration         | Data sent                                                                                                                                            |
| ------------------- | --------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| Licence billing     | `MATTRAX_LICENSE_KEY` | A daily count of enrolled devices and tenants, plus the licence summary, portal, checkout and invoice requests an owner starts.                      |
| Vendor APNs CSR     | `MATTRAX_LICENSE_KEY` | The deployment origin and the public APNs CSR (public key, tenant name and id). The vendor signs it; the private key stays local.                    |
| Deployment identity | `MATTRAX_LICENSE_KEY` | The public Ed25519 key and fingerprint, plus a signature over usage and heartbeat calls. See [Deployment identity](/operations/deployment-identity). |

The licence key is issued against the cloud billing account (see
[Operations](/admin/operations#deployment-licences)) and authenticates billing
and identity-signing calls. It is not used for push. Apple delivery uses the
tenant certificate and the container's own outbound connection, so push works
without a licence; a licence is required for billing, the paid deployment
record, and optional vendor-signed CSR issuance. Manual CSRs remain available
when the vendor gate is closed or services is unreachable.

Self-hosted deployments are billed to the operator for the whole deployment,
based on enrolled devices. The install does not need its own Stripe account:

```bash
MATTRAX_LICENSE_KEY=mtx_lic_...
```

The deployment reports its enrolled device and tenant counts once a day; the
cloud keeps the Stripe subscription quantity in step. Settings → Billing shows
the licence status, Stripe Checkout, the customer portal and invoices from the
cloud. Without a licence the rest of the product keeps running, including APNs
push; the billing page reports that the deployment is unlicensed.

Your deployment's own product analytics is separate and opt-in: the
dashboard and API send events only when you configure `POSTHOG_KEY`. Pushes
go directly to Apple, so no push metadata reaches the Mattrax operator.
See [Monitoring](/operations/monitoring) for the analytics and metrics your
deployment exposes.

## Operations

- **Upgrades.** Pull the release you want and restart, as shown in
  [Version pinning and upgrades](#version-pinning-and-upgrades). Migrations are
  applied on start. Upgrading from a pre-Node image re-homes object storage: the
  old workerd/Miniflare local bucket is not readable by the Node runtime. Export
  or restore tenant files and backups through the product before switching, or
  copy them into `/data/storage` using the same keys.
- **MySQL 26.10.** The bundled compose file now runs MySQL 26.10. A 26.10 server
  refuses to start on an 8.4 data directory (`Invalid MySQL server upgrade`), so
  an existing stack must dump and restore rather than swap the image under the
  `mattrax-mysql` volume: dump from the old container with
  `mysqldump --databases mattrax`, start 26.10 with an empty volume, and load the
  dump before starting the app. A development stack can simply recreate the volume.
- **Device search FULLTEXT upgrade.** The device-search migration adds a
  stored generated column, backfills `search_org`, and builds a FULLTEXT
  index. MySQL rebuilds the `device` table (COPY algorithm) and then builds the
  FTS index, so schedule a maintenance window proportional to fleet size. The
  migration is guarded/resumable: triggers are installed before the backfill,
  each step checks `information_schema`, and re-running it skips completed
  steps. The UPDATE trigger only recomputes `search_org` when
  `organization_id` changes, so a normal check-in pays the equality check
  (about 21 µs/row over 1,000 local updates) rather than the normalisation
  regexp. The FTS columns/index/triggers are outside the drizzle snapshot.
- **Backups.** Back up MySQL and the `mattrax-data` volume. The volume holds
  tenant file uploads, configuration profiles, app packages and backups created
  by the scheduled job.
- **Health.** `GET /api/health` is a liveness check. `GET /api/ready` checks the database,
  writes/reads/deletes a probe object on the `/data` volume, and verifies the mailer is
  configured. It returns 503 when the database, the `/data` volume or a configured mailer
  is unusable. With no mail transport (or `MATTRAX_EMAIL_DISABLED=1`) `checks.mailer` is
  `skipped` and the overall status is `degraded` (HTTP 200) rather than unhealthy.
- **Backups and restore.** The daily job writes tenant bundles into the `mattrax-data`
  volume. Owners can pin, unpin, delete and download them from Settings → Backups;
  restoring requires downloading a bundle and uploading it again. The restore runs in
  place, shows what will change first and creates a pinned pre-restore snapshot. See
  [Operations](/admin/operations#restoring-in-place). To move a tenant in or out of
  this deployment without re-enrolling devices, see
  [Move a deployment](/operations/cutover).
- **Scheduled work.** The Node scheduler runs the same cron expressions as the
  hosted Worker: daily maintenance and tenant backups, plus the hourly
  outbox/Entra/certificate sweep.
- **Scaling.** Run one container per database. Object storage is the local
  filesystem volume, not a shared service.

## Limitations

- R2 is local to the `/data` volume; it is not replicated off the host.
- Only `linux/amd64` images are published. An arm64 build is not available yet;
  ARM hosts run the amd64 image under emulation.
- Managed Android Pub/Sub still points at the hosted services if configured,
  and is otherwise disabled.
- Push delivery is in-process and non-durable. A crash, a full queue or a
  shutdown that exceeds the grace period can drop a wake-up push; devices
  converge on their next poll.
