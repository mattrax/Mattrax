//! Tracing setup: console logs plus optional OpenTelemetry export.
//!
//! Every span and event goes through `tracing`. When an OTLP endpoint is
//! configured through the standard OpenTelemetry environment variables, spans
//! are exported as traces and events as logs over OTLP/HTTP:
//!
//! | Variable | Meaning |
//! | --- | --- |
//! | `OTEL_EXPORTER_OTLP_ENDPOINT` | Base OTLP/HTTP endpoint. Enables export. |
//! | `OTEL_EXPORTER_OTLP_{TRACES,LOGS}_ENDPOINT` | Per-signal endpoint override. |
//! | `OTEL_EXPORTER_OTLP_HEADERS` | Auth headers, e.g. `Authorization=Bearer ...` |
//! | `OTEL_EXPORTER_OTLP_{TRACES,LOGS}_HEADERS` | Per-signal headers, replacing the base ones. |
//! | `OTEL_SERVICE_NAME` | `service.name`; defaults to the binary name. |
//! | `OTEL_RESOURCE_ATTRIBUTES` | Extra `key=value` resource attributes. |
//! | `OTEL_SDK_DISABLED` | `true` disables all export. |
//! | `OTEL_{TRACES,LOGS}_EXPORTER` | `none` disables that signal. |
//! | `OTEL_BSP_*`, `OTEL_BLRP_*` | Batch span and log processor tuning. |
//! | `RUST_LOG` | Console (and export) filter. |
//!
//! There is nothing provider-specific here: any backend that accepts OTLP/HTTP
//! works, including a Collector, Axiom, Honeycomb, Grafana, or Sentry.
//!
//! Export is opt-in: without an endpoint variable, traces and logs stay local.

use std::env;
use std::io::IsTerminal as _;

use opentelemetry::trace::TracerProvider as _;
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::SdkLoggerProvider;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::{LevelFilter, Targets, filter_fn};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::error::Error;

/// Installs the global subscriber, with OTLP exporters when configured.
///
/// Dropping the returned value flushes and shuts the exporters down.
pub fn init() -> Result<Telemetry, Error> {
    mttx_api_backend::install_tls_provider();

    // `Resource::builder` already applies `OTEL_SERVICE_NAME` and
    // `OTEL_RESOURCE_ATTRIBUTES`, and falls back to the binary name.
    let resource = Resource::builder().build();
    let tracer_provider = tracer_provider(&resource)?;
    let logger_provider = logger_provider(&resource)?;

    let trace_layer = tracer_provider.as_ref().map(|provider| {
        opentelemetry::global::set_tracer_provider(provider.clone());
        tracing_opentelemetry::layer().with_tracer(provider.tracer("mattrax"))
    });
    // The SDK's own events would otherwise be exported through itself.
    let log_layer = logger_provider.as_ref().map(|provider| {
        OpenTelemetryTracingBridge::new(provider).with_filter(filter_fn(|metadata| {
            !metadata.target().starts_with("opentelemetry")
        }))
    });

    tracing_subscriber::registry()
        .with(console_filter())
        .with(tracing_subscriber::fmt::layer().with_ansi(std::io::stdout().is_terminal()))
        .with(trace_layer)
        .with(log_layer)
        .init();

    Ok(Telemetry {
        tracer_provider,
        logger_provider,
    })
}

/// Builds a target-level filter from `RUST_LOG`.
///
/// Supports the common comma-separated `level` and `target=level` directives
/// (for example `info,mattrax=debug,hyper=warn`). Invalid input falls back to
/// the default `info` level.
fn console_filter() -> Targets {
    let Some(raw) = env::var("RUST_LOG")
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        return default_filter();
    };
    parse_filter(&raw).unwrap_or_else(default_filter)
}

fn default_filter() -> Targets {
    Targets::new().with_default(LevelFilter::INFO)
}

fn parse_filter(raw: &str) -> Option<Targets> {
    let mut targets = default_filter();
    let mut saw_directive = false;
    for directive in raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        saw_directive = true;
        if let Some((target, level)) = directive.split_once('=') {
            let target = target.trim();
            let level = level.trim().parse::<LevelFilter>().ok()?;
            if target.is_empty() {
                return None;
            }
            targets = targets.with_target(target, level);
        } else if let Ok(level) = directive.parse::<LevelFilter>() {
            targets = targets.with_default(level);
        } else {
            targets = targets.with_target(directive, LevelFilter::TRACE);
        }
    }
    saw_directive.then_some(targets)
}

/// The OpenTelemetry exporters, kept alive for the process and flushed on drop.
#[derive(Debug)]
pub struct Telemetry {
    tracer_provider: Option<SdkTracerProvider>,
    logger_provider: Option<SdkLoggerProvider>,
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Some(provider) = &self.tracer_provider
            && let Err(error) = provider.shutdown()
        {
            eprintln!("error: could not flush OpenTelemetry spans: {error}");
        }
        if let Some(provider) = &self.logger_provider
            && let Err(error) = provider.shutdown()
        {
            eprintln!("error: could not flush OpenTelemetry logs: {error}");
        }
    }
}

// The exporters read their endpoint, headers, protocol, timeout and
// compression from the `OTEL_EXPORTER_OTLP_*` variables.

fn tracer_provider(resource: &Resource) -> Result<Option<SdkTracerProvider>, Error> {
    if !export_enabled("TRACES") {
        return Ok(None);
    }

    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .build()
        .map_err(|error| format!("could not build the OTLP span exporter: {error}"))?;

    Ok(Some(
        SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_batch_exporter(exporter)
            .build(),
    ))
}

fn logger_provider(resource: &Resource) -> Result<Option<SdkLoggerProvider>, Error> {
    if !export_enabled("LOGS") {
        return Ok(None);
    }

    let exporter = opentelemetry_otlp::LogExporter::builder()
        .with_http()
        .build()
        .map_err(|error| format!("could not build the OTLP log exporter: {error}"))?;

    Ok(Some(
        SdkLoggerProvider::builder()
            .with_resource(resource.clone())
            .with_batch_exporter(exporter)
            .build(),
    ))
}

/// Whether `signal` (`TRACES` or `LOGS`) should be exported.
fn export_enabled(signal: &str) -> bool {
    if env_value("OTEL_SDK_DISABLED").is_some_and(|value| is_true(&value)) {
        return false;
    }

    if env_value(&format!("OTEL_{signal}_EXPORTER"))
        .is_some_and(|value| value.eq_ignore_ascii_case("none"))
    {
        return false;
    }

    env_value(&format!("OTEL_EXPORTER_OTLP_{signal}_ENDPOINT")).is_some()
        || env_value("OTEL_EXPORTER_OTLP_ENDPOINT").is_some()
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
