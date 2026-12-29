# mattrax

Mattrax HTTP server.

## Configuration

Every setting comes from environment variables. A `.env` file in the working directory or a parent is loaded first, and variables already set win:

| Setting | Environment variable | Default |
| --- | --- | --- |
| Public origin | `MATTRAX_PUBLIC_URL` | Debug: `http://localhost:9005`. Release: required. |
| Listen address | `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` |
| Data directory | `MATTRAX_DATA_DIR` | Debug: `<crate>/data`. Release: `/opt/mattrax`. |
| Database URL | `MATTRAX_DATABASE_URL` | `sqlite://<data-dir>/mattrax.db` |
| Storage URL | `MATTRAX_STORAGE_URL` | `fs://<data-dir>/storage` |
| Secret key | `MATTRAX_SECRET_KEY` (base64 of 32 bytes, or `@/path`) | Debug: generated at `<data-dir>/secret.key`. Release: required. |
| Restart handoff directory | `MATTRAX_RESTART_STATE_DIR` | `<data-dir>/run`, or a short hashed directory under the OS temp directory when that is too long for a Unix control socket |
| Cloud Services | `MATTRAX_SERVICES` (`on` or `off`) | `on`. The URL is `https://mattrax.app`; only debug builds read `MATTRAX_SERVICES_URL`. |
| APNs endpoint | `MATTRAX_APNS_URL` | Apple production. For testing only. |
| Web analytics | `MATTRAX_ANALYTICS` (`on` or `off`) | `off`. `on` loads PostHog in the web UI through the server's proxy. |
| Tenant creators | `MATTRAX_TENANT_CREATORS` (`secret:<sha256 hex>`, `services`, `mattrax:email=…`, `mattrax:email_domain=…` and `mattrax:subject=…`, comma-separated, or `none`) | Required. |

`mattrax serve` takes no arguments, and there is no server config file. See
[Self-hosting](../../docs/self-hosting.md#configuration) for every variable and
[creating tenants](../../docs/self-hosting.md#creating-tenants) for
`MATTRAX_TENANT_CREATORS`.

The data directory holds the development secret key (`secret.key`) and the
default local database and storage when their URLs are not overridden.

### Depot

Metadata is stored in a depot selected by the database URL scheme:

- `sqlite://<path>`: a local SQLite database. This is the default and needs no
  external service. Missing directories and files are created. It defaults to
  `sqlite://<data-dir>/mattrax.db`.
- `mysql://<user>:<password>@<host>:<port>/<database>`: a MySQL database.

The depot creates its `depot_entries` table on startup when missing.

### Storage

Files are stored in a backend selected by the storage URL scheme:

- `fs://<path>` or `file://<path>`: a local directory. This is the default and
  needs no external service; missing directories are created. It defaults to
  `fs://<data-dir>/storage` (`apps/mattrax/data/storage` in debug builds).
- `s3://<bucket>`: AWS S3. The endpoint comes from `AWS_ENDPOINT_URL_S3` or
  `AWS_ENDPOINT_URL` when set, otherwise `https://s3.<region>.amazonaws.com`.
  The region comes from `AWS_REGION` or `AWS_DEFAULT_REGION` (`us-east-1` by
  default).
- `http(s)://<endpoint>/<bucket>`: an S3-compatible endpoint, addressed path
  style, e.g. `http://localhost:9000/mattrax`.

S3 credentials come from `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, plus
`AWS_SESSION_TOKEN` for temporary credentials. When they are unset, `s3://`
uses the EC2 instance's IAM role through the instance metadata service and
refreshes the credentials before they expire. `AWS_EC2_METADATA_SERVICE_ENDPOINT`
overrides the metadata endpoint and `AWS_EC2_METADATA_DISABLED=true` disables it.
Signing is SigV4 with the `rusty-s3` crate.

`mattrax` loads `.env` from the working directory or a parent before reading
the environment, so secrets can stay out of shell history. Copy
[`.env.example`](../../.env.example) to `.env` (git-ignored) and fill it in;
variables already set in the environment win.

Storage is checked (`HeadBucket` for S3, directory metadata for filesystem)
and the depot is pinged before the listener binds; the server exits with a clear
error if either is unreachable. `GET /api/v1/health` checks both again on every
request and answers `503 Service Unavailable` with the reason when a check
fails.

## Zero-downtime restarts

`mattrax serve` uses `ruse-restart`: the active process owns the public
listener and passes a duplicate to a new process over a Unix socket. Start the
new binary with the same `MATTRAX_LISTEN_ADDR` and `MATTRAX_RESTART_STATE_DIR`
while the old one runs; the old process keeps serving until the new process is
ready, then drains and exits. Keep an explicit state directory short (for example
`/opt/mattrax/run`) because it holds a Unix control socket, and make it
writable by the server user with mode `0700`. When `MATTRAX_RESTART_STATE_DIR` is
unset and `<data-dir>/run` is too long, the server uses a short hashed directory
under the OS temp directory derived from `MATTRAX_DATA_DIR`.

SQLite uses WAL and a busy timeout, so the overlapping old/new processes can
share the database during a handoff.

## Mattrax Cloud

`apps/mattrax/cloud/deploy.sh` builds and deploys the production server. See
[`cloud/README.md`](cloud/README.md) for how it works and the CloudFront setup.

## Tracing

Logs and request spans go through `tracing`. Set `RUST_LOG` to change the
filter (default: `info`).

Requests and logs are also exported over OTLP/HTTP when an endpoint is configured with
the standard OpenTelemetry variables:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://api.axiom.co \
OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer $AXIOM_TOKEN,x-axiom-dataset=mattrax" \
OTEL_SERVICE_NAME=mattrax \
mattrax serve
```

Any OTLP/HTTP backend works, for example a Collector, Grafana, Honeycomb,
Axiom, or Sentry. Supported variables include
`OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_{TRACES,LOGS}_ENDPOINT`,
`OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_EXPORTER_OTLP_{TRACES,LOGS}_HEADERS`,
`OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES`, `OTEL_SDK_DISABLED`,
`OTEL_{TRACES,LOGS}_EXPORTER`, and the `OTEL_BSP_*` and `OTEL_BLRP_*` batch
tuning variables. Signal-specific headers replace the base headers, which is
how traces and logs go to different Axiom datasets.

Export is off unless an OTLP endpoint (or a signal-specific endpoint) is set.
Each request produces one span with OpenTelemetry HTTP attributes, the matched
route (`http.route`), and the endpoint's operation ID and group.