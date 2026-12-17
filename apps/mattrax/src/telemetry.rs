//! Tracing setup: console logs plus optional OpenTelemetry export.
//!
//! Every span and event goes through `tracing`. When an OTLP endpoint is
//! configured through the standard OpenTelemetry environment variables, the
//! same spans are also exported over OTLP/HTTP:
//!
//! | Variable | Meaning |
//! | --- | --- |
//! | `OTEL_EXPORTER_OTLP_ENDPOINT` | Base OTLP/HTTP endpoint. Enables export. |
//! | `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` | Trace-specific endpoint override. |
//! | `OTEL_EXPORTER_OTLP_HEADERS` | Auth headers, e.g. `Authorization=Bearer ...` |
//! | `OTEL_EXPORTER_OTLP_TRACES_HEADERS` | Trace-specific headers override. |
//! | `OTEL_SERVICE_NAME` | `service.name`; defaults to the binary name. |
//! | `OTEL_RESOURCE_ATTRIBUTES` | Extra `key=value` resource attributes. |
//! | `OTEL_SDK_DISABLED` | `true` disables all export. |
//! | `OTEL_TRACES_EXPORTER` | `none` disables trace export. |
//! | `OTEL_BSP_*` | Batch span processor tuning. |
//! | `RUST_LOG` | Console (and export) filter. |
//!
//! There is nothing provider-specific here: any backend that accepts OTLP/HTTP
//! works, including a Collector, Axiom, Honeycomb, Grafana, or Sentry.
//!
//! Export is opt-in: without an endpoint variable, traces stay local.

use std::env;

use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::error::Error;

/// Console filter used when `RUST_LOG` is unset.
const DEFAULT_FILTER: &str = "info";

/// Installs the global subscriber, with an OTLP exporter when configured.
///
/// Dropping the returned value flushes and shuts the exporter down.
pub fn init() -> Result<Telemetry, Error> {
    mttx_api_backend::install_tls_provider();
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));

    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer());

    let provider = otlp_provider()?;

    match &provider {
        Some(provider) => {
            opentelemetry::global::set_tracer_provider(provider.clone());
            registry
                .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("mattrax")))
                .init();
        }
        None => registry.init(),
    }

    Ok(Telemetry { provider })
}

/// The OpenTelemetry exporter, kept alive for the process and flushed on drop.
#[derive(Debug)]
pub struct Telemetry {
    provider: Option<SdkTracerProvider>,
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Some(provider) = &self.provider
            && let Err(error) = provider.shutdown()
        {
            eprintln!("error: could not flush OpenTelemetry spans: {error}");
        }
    }
}

/// Builds the OTLP exporter only when the environment asks for one.
fn otlp_provider() -> Result<Option<SdkTracerProvider>, Error> {
    if !otlp_enabled() {
        return Ok(None);
    }

    // The exporter reads its endpoint, headers, protocol, timeout and
    // compression from the `OTEL_EXPORTER_OTLP_*` variables.
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .build()
        .map_err(|error| format!("could not build the OTLP exporter: {error}"))?;

    let provider = SdkTracerProvider::builder()
        // `Resource::builder` already applies `OTEL_SERVICE_NAME` and
        // `OTEL_RESOURCE_ATTRIBUTES`, and falls back to the binary name.
        .with_resource(opentelemetry_sdk::Resource::builder().build())
        .with_batch_exporter(exporter)
        .build();

    Ok(Some(provider))
}

/// Whether the environment opts into OTLP export.
fn otlp_enabled() -> bool {
    if env_value("OTEL_SDK_DISABLED").is_some_and(|value| is_true(&value)) {
        return false;
    }

    if env_value("OTEL_TRACES_EXPORTER").is_some_and(|value| value.eq_ignore_ascii_case("none")) {
        return false;
    }

    [
        "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
        "OTEL_EXPORTER_OTLP_ENDPOINT",
    ]
    .iter()
    .any(|name| env_value(name).is_some())
}

fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn is_true(value: &str) -> bool {
    value.eq_ignore_ascii_case("true") || value == "1"
}
