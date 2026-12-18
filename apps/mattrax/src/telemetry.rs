use crate::error::Error;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::trace::SdkTracerProvider;
use std::env;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
pub fn init() -> Result<Telemetry, Error> {
    mttx_api_backend::install_tls_provider();
    let registry = tracing_subscriber::registry()
        .with(console_filter())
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
fn console_filter() -> Targets {
    let Some(raw) = env_value("RUST_LOG") else {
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
fn otlp_provider() -> Result<Option<SdkTracerProvider>, Error> {
    if !otlp_enabled() {
        return Ok(None);
    }
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .build()
        .map_err(|error| format!("could not build the OTLP exporter: {error}"))?;
    let provider = SdkTracerProvider::builder()
        .with_resource(opentelemetry_sdk::Resource::builder().build())
        .with_batch_exporter(exporter)
        .build();
    Ok(Some(provider))
}
fn otlp_enabled() -> bool {
    let disabled = env_value("OTEL_SDK_DISABLED").is_some_and(|value| is_true(&value))
        || env_value("OTEL_TRACES_EXPORTER")
            .is_some_and(|value| value.eq_ignore_ascii_case("none"));
    !disabled
        && [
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
