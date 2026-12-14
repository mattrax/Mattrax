# mattrax

Mattrax HTTP server.

## Configuration

`mattrax serve` takes the S3 bucket URL and listen address from arguments or
the environment:

| Setting | Argument | Environment variable | Default |
| --- | --- | --- | --- |
| Bucket URL | `<bucket-url>` | `MATTRAX_BUCKET_URL` | required |
| Listen address | `--listen <addr>` | `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` |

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