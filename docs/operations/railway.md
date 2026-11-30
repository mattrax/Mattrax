# Railway hosting

The hosted public host can run on Railway instead of Cloudflare Workers. One
Node container serves the dashboard, the API and the MDM endpoints, with
CloudFront in front for viewer TLS and optional device mTLS. This guide covers
the Railway side; see [CloudFront](/operations/cloudfront) for the edge.

This is a host move, not a new API host. `ORIGIN` must stay the hostname
devices already have in their enrollment profiles, because it produces Apple's
`ServerURL`, Windows discovery URLs and the Android Pub/Sub audience.

## What runs

`apps/docker` builds `ghcr.io/mattrax/mattrax`, a distroless image that runs:

- the SolidStart dashboard on every path except `/api`, `/mdm` and `/scim`;
- the shared API/MDM runtime on those three prefixes;
- the in-process scheduler for the daily and hourly jobs;
- MySQL migrations on start;
- local object storage under `/data`.

Apple and Windows push and device identity work without Cloudflare: the API
opens HTTP/2 directly to APNs, and the edge adapter maps CloudFront's verified
viewer certificate to the same internal identity headers the Worker used.

## Image source

The image is published by `.github/workflows/release.yml`:

```bash
docker pull ghcr.io/mattrax/mattrax:1.4.0
```

Pin an immutable `<version>` tag for production. `latest` follows the newest
stable release and only moves forward. Release images are `linux/amd64` only.

GHCR creates the package private. An organisation owner must open the
`mattrax` package settings on GitHub and change its visibility to **Public**
before Railway (or any self-hoster) can pull without credentials. If the
package must stay private, add registry credentials in Railway instead of
making it public. Never put a token in this repository.

### Deploying the published image

In Railway, create a service and choose **Docker Image** as its source:

```text
ghcr.io/mattrax/mattrax:1.4.0
```

Railway starts the image's own `ENTRYPOINT`/`CMD`; do not add a start command.
The image listens on `$PORT` (default `8080`), which Railway injects.

### Building from this repository

If the service builds from source, point its config-as-code file at
`/apps/docker/railway.json` (Service → Settings → Config-as-code). That file
sets the Dockerfile, healthcheck, restart policy, one replica, the `/data`
mount requirement and a 20-second drain. Railway's config-as-code is being
replaced by its Infrastructure as Code format; if the project has migrated,
encode the same values there. `numReplicas` in config-as-code is a legacy
deployment setting: also confirm **1** replica in the service settings after
each migration, because the dashboard is authoritative on newer Railway
projects. The dashboard and source deploy do not need the file at the
repository root.

The Docker build context must be the repository root: the Dockerfile copies the
whole monorepo, builds the dashboard/API bundles and stages the production
dependencies. Do not set a Railway root directory that excludes the workspace.

## Required service settings

| Setting          | Value                                                         |
| ---------------- | ------------------------------------------------------------- |
| Replicas         | **1**. The volume is local and the scheduler is a singleton.  |
| Volume           | Mount a persistent volume at `/data`.                         |
| Healthcheck path | `/api/health` (liveness; no database query).                  |
| Networking       | Generate a public domain for the CloudFront origin only.      |
| Restart policy   | `ON_FAILURE`, 10 retries (the checked-in config).             |
| Drain            | At least 20 seconds (graceful shutdown is 10s, hard cap 15s). |

Railway mounts one volume into one service instance. Running two replicas
against the same SQLite-like local storage is unsupported; the cron advisory
lock makes an accidental second instance safe for scheduled jobs, but not for
file uploads or backups.

## Environment variables

Set these on the Railway service. Values are secrets or deployment settings;
none belong in the repository.

| Variable                     | Required | Purpose                                                                                                                 |
| ---------------------------- | -------- | ----------------------------------------------------------------------------------------------------------------------- |
| `ORIGIN`                     | yes      | Canonical public HTTPS origin. Must match the CloudFront alias and every installed device profile.                      |
| `AUTH_SECRET`                | yes      | At least 32 bytes. Same value as the Worker it replaces.                                                                |
| `DATABASE_URL`               | yes      | MySQL URL. Use the Railway MySQL service's reference variable.                                                          |
| `MATTRAX_EDGE`               | edge     | `cloudfront` enables the opt-in edge adapter. Leave unset for direct/self-hosted.                                       |
| `MATTRAX_EDGE_ORIGIN_SECRET` | edge     | At least 32 characters. Must equal the CloudFront origin custom header `x-mattrax-edge-secret`.                         |
| `DATA_DIR`                   | no       | Defaults to `/data`; keep it on the mounted volume.                                                                     |
| `PORT`                       | no       | Railway injects it; the image defaults to `8080`.                                                                       |
| `SKIP_MIGRATIONS`            | no       | Set only if migrations run in a separate job.                                                                           |
| Integration variables        | no       | APNs, Entra, Google, Android, SMTP, branding and analytics as documented in [Configuration](/operations/configuration). |

Generate the origin secret once and store it as a Railway secret:

```bash
openssl rand -base64 48
```

Do **not** set `TRUST_DEVICE_IDENTITY_HEADERS` or
`TRUSTED_DEVICE_IDENTITY_PEERS` for the CloudFront topology, and leave
`TRUST_PROXY_HEADERS` unset. The edge adapter derives device identity from
CloudFront's verified certificate headers and the client address from
`CloudFront-Viewer-Address`; the runtime strips caller-supplied identity and
forwarding headers at the Node boundary.

## Database

Use a Railway MySQL service (or an external MySQL 26.10). The container applies
Drizzle migrations before it starts listening, so the first deployment can take
longer than the healthcheck grace. The checked-in config allows 300 seconds.

Point `DATABASE_URL` at the database. Use Railway's reference variable rather
than copying the password into the repository or a shell history. A TLS URL
follows the same `ssl-mode` rules as the self-hosted image.

## Storage

`/data` is the object store: tenant uploads, app packages, configuration
profiles, backups and the readiness probe. It is not replicated off the volume.
Back it up with Railway volume backups, or mount a scheduled export, before
upgrading or moving hosts. An S3 adapter is not included in this slice: the Node
runtime currently binds the R2 interface to this filesystem. If `/data` cannot
be durable, that adapter is required before production traffic moves.

This is the main rollback risk: objects written to the Railway volume are not in
Cloudflare R2. Copy `/data/storage` back into the R2 bucket (same keys) before
rolling back to the Worker, or keep Railway alive read-only while the fleet is
verified.

## Scheduled work

The Node host runs the same cron expressions as the Worker: daily maintenance
and tenant backups, plus the hourly outbox, Entra and certificate sweep. Each
tick takes a MySQL advisory lock (`GET_LOCK`) named from the database and
origin. A second instance logs a skip and does no work; the lock is released on
tick completion or when the connection closes after a crash.

Run one replica; storage still requires it, not only cron.

## Health and observability

- `GET /api/health` is the Railway healthcheck. It returns `200` without
  touching MySQL and is the only edge-secret exemption (`GET`/`HEAD` on that
  exact path) so Railway can poll the container directly.
- `GET /api/ready` runs database, `/data` write/read/delete and mailer probes.
  In edge mode it requires the CloudFront origin secret; call it through the
  distribution or add `x-mattrax-edge-secret` when testing the origin.
- `GET /api/metrics` stays closed unless `MATTRAX_METRICS=public` or
  `MATTRAX_METRICS=token` with `MATTRAX_METRICS_TOKEN` is set.
- Container logs go to Railway's log stream. The process logs request summaries,
  cron starts/skips/failures and shutdown progress; secrets and bodies are not
  logged.

## First deployment checklist

1. Create MySQL and bind `DATABASE_URL`.
2. Mount the volume at `/data`; set one replica.
3. Generate the edge secret and set `MATTRAX_EDGE=cloudfront` and
   `MATTRAX_EDGE_ORIGIN_SECRET` **before the first deploy**. Without edge mode
   the Railway public domain exposes the dashboard and API directly during
   setup; with it, everything except `GET`/`HEAD /api/health` answers 403 until
   CloudFront presents the same secret.
4. Set `ORIGIN`, `AUTH_SECRET` and the integration variables.
5. Deploy with the healthcheck. Confirm `/api/health` is green and a direct
   `/api/version` is 403.
6. Create the CloudFront distribution with the same origin secret (see
   [CloudFront](/operations/cloudfront)), then test a device check-in and a
   dashboard login through CloudFront before changing DNS. Keep the Worker
   route as the rollback.

## Rolling back to Cloudflare

The Worker and the Node host can share MySQL during the cutover. To roll back:

1. Point the hostname's DNS back at Cloudflare (or re-enable the Worker route).
2. Disable `MATTRAX_EDGE` on Railway if it will stay online, or stop the
   Railway service. The Worker does not need the edge secret.
3. Copy any objects written under `/data/storage` into R2 before relying on the
   Worker for uploads and backups.
4. Restore the Worker's previous deployment if the bad change was code, not
   infrastructure. Migrations are forward-only, so roll back only code that is
   compatible with the current schema.

Keep the Worker deployment and its secrets until the Railway host has served a
full device check-in cycle and the dashboard has been verified.
