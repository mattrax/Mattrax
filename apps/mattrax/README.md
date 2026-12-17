# mattrax

Mattrax HTTP server.

## Configuration

`mattrax serve` takes the storage URL, database URL and listen address from
arguments or the environment:

| Setting | Argument | Environment variable | Default |
| --- | --- | --- | --- |
| Storage URL | `<storage-url>` | `MATTRAX_STORAGE_URL` (or `MATTRAX_BUCKET_URL`) | `<crate>/data/storage` (dev), `/opt/mattrax/storage` (release) |
| Database URL | — | `MATTRAX_DATABASE_URL` | `<crate>/data/mattrax.db` (dev), `/opt/mattrax/mattrax.db` (release) |
| Listen address | `--listen <addr>` | `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` |

### Depot

Metadata is stored in a depot selected by the database URL scheme:

- `sqlite://<path>`: a local SQLite database. This is the default and needs no
  external service. Missing directories and files are created. Debug builds
  default to `sqlite://<crate>/data/mattrax.db`; release builds default to
  `sqlite:///opt/mattrax/mattrax.db`.
- `mysql://<user>:<password>@<host>:<port>/<database>`: a MySQL database.

The depot creates its `depot_entries` table on startup when missing.

### Storage

Files are stored in a backend selected by the storage URL scheme:

- `fs://<path>` or `file://<path>`: a local directory. This is the default and
  needs no external service; missing directories are created. Debug builds
  default to `fs://<crate>/data/storage` (the `data` directory inside this
  crate); release builds default to `fs:///opt/mattrax/storage`.
- `s3://<bucket>`: AWS S3. The endpoint comes from `AWS_ENDPOINT_URL_S3` or
  `AWS_ENDPOINT_URL` when set, otherwise `https://s3.<region>.amazonaws.com`.
  The region comes from `AWS_REGION` or `AWS_DEFAULT_REGION` (`us-east-1` by
  default).
- `http(s)://<endpoint>/<bucket>`: an S3-compatible endpoint, addressed path
  style, e.g. `http://localhost:9000/mattrax`.

S3 credentials come from `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, plus
`AWS_SESSION_TOKEN` for temporary credentials. Signing is SigV4 with the
`rusty-s3` crate.

`mattrax` loads `.env` from the working directory or a parent before reading
the environment, so secrets can stay out of shell history. Copy
[`.env.example`](.env.example) to `.env` (git-ignored) and fill it in;
variables already set in the environment win.

Storage is checked (`HeadBucket` for S3, directory metadata for filesystem)
and the depot is pinged before the listener binds; the server exits with a clear
error if either is unreachable. `GET /api/v1/health` checks both again on every
request and answers `503 Service Unavailable` with the reason when a check
fails.

## Tracing

Logs and request spans go through `tracing`. Set `RUST_LOG` to change the
filter (default: `info`).

Requests are also exported over OTLP/HTTP when an endpoint is configured with
the standard OpenTelemetry variables:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=https://api.axiom.co \
OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer $AXIOM_TOKEN,x-axiom-dataset=mattrax" \
OTEL_SERVICE_NAME=mattrax \
mattrax serve s3://bucket
```

Any OTLP/HTTP backend works, for example a Collector, Grafana, Honeycomb,
Axiom, or Sentry. Supported variables include
`OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`,
`OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_EXPORTER_OTLP_TRACES_HEADERS`,
`OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES`, `OTEL_SDK_DISABLED`,
`OTEL_TRACES_EXPORTER`, and the `OTEL_BSP_*` batch tuning variables.

Export is off unless an OTLP endpoint (or the trace-specific endpoint) is set.
Each request produces one span with OpenTelemetry HTTP attributes, the matched
route (`http.route`), and the endpoint's operation ID and group.