//! `mattrax serve`: run the HTTP server against an S3-compatible bucket.

use std::env;

use lexopt::prelude::*;
use ruse::{Endpoint, ErasedEndpoint, Response, Responses, Router, status};
use ruse_openapi::{ExternalDocs, OpenAPI};

use super::{Command, print_command_help, print_version};
use crate::error::{Error, Usage};

pub const COMMAND: Command = Command {
    name: "serve",
    about: "Serve the HTTP API backed by an S3-compatible bucket",
    usage: "mattrax serve [--listen <addr>] [<bucket-url>]",
    run,
};

/// `GET /`: send visitors to the API reference until there is a landing page.
///
/// Registered after the document is generated, so the redirect is not part of
/// the API contract.
fn root() -> ErasedEndpoint {
    Endpoint::<(), Response<status::Code<302>, ()>>::get("getRoot", "/")
        .responses(
            Response::<status::Code<302>, ()>::new()
                .header("location", "/api/docs")
                .no_content(),
        )
        .handle(|_request| async { Ok(Responses::new(())) })
}

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut bucket = None;
    let mut listen = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_command_help(&COMMAND);
                println!();
                println!("The bucket URL can also be set with MATTRAX_BUCKET_URL.");
                println!(
                    "The listen address can also be set with MATTRAX_LISTEN_ADDR (default 0.0.0.0:9005)."
                );
                return Ok(());
            }
            Long("listen") => {
                let value = parser.value()?.string()?;
                if value.trim().is_empty() {
                    return Err(Usage::new(
                        "--listen needs an address and port, e.g. '0.0.0.0:9005'",
                    )
                    .into());
                }
                listen = Some(value);
            }
            Value(value) => {
                let value = value.into_string().map_err(|value| {
                    Usage::new(format!(
                        "bucket URL is not valid UTF-8: '{}'",
                        value.to_string_lossy()
                    ))
                })?;

                if bucket.is_some() {
                    return Err(Usage::new(format!("unexpected argument '{value}'")).into());
                }

                bucket = Some(value);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let bucket_url = bucket
        .or_else(|| env_value("MATTRAX_BUCKET_URL"))
        .ok_or_else(|| {
            Usage::new(
                "no S3 bucket configured; pass it as an argument (`mattrax serve <bucket-url>`) or set MATTRAX_BUCKET_URL",
            )
        })?;

    let listen = listen
        .or_else(|| env_value("MATTRAX_LISTEN_ADDR"))
        .unwrap_or_else(|| "0.0.0.0:9005".to_owned());

    let bucket = mttx_server::Bucket::from_url(&bucket_url)?;
    let telemetry = crate::telemetry::init()?;

    let router = Router::new()
        .nest(
            "/api/v1",
            Router::new().group(mttx_server::system(bucket.clone())),
        )
        .annotate(OpenAPI::Summary(
            "Open device management infrastructure for Apple, Windows, Android, and Linux fleets.",
        ))
        .annotate(OpenAPI::Description(
            "The HTTP API for managing a Mattrax deployment: organisation settings, devices, policies and enrollment.\n\n\
             See https://mattrax.app for documentation.",
        ))
        .annotate(OpenAPI::ExternalDocs(&ExternalDocs {
            url: "https://mattrax.app",
            description: Some("Mattrax website"),
        }))
        // One span per request, with OpenTelemetry's HTTP attributes.
        .layer(ruse_tracing::Tracing::new());

    let spec = ruse_openapi::generate(
        &router,
        ruse_openapi::Info::new("Mattrax", env!("CARGO_PKG_VERSION")),
    )
    .map_err(|error| format!("could not generate the OpenAPI document: {error}"))?;

    let router = router
        .with(ruse_openapi::json_endpoint("/api/openapi.json", spec))
        .merge(ruse_openapi::scalar::docs("/api/docs", "/api/openapi.json"))
        .with(root());

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the async runtime: {error}"))?
        .block_on(async {
            // Fail before opening a socket if the bucket is unreachable.
            bucket
                .check()
                .await
                .map_err(|error| format!("S3 health check failed: {error}"))?;

            // Bind first so a bad address fails before the startup banner.
            let listener = tokio::net::TcpListener::bind(&listen)
                .await
                .map_err(|error| format!("could not listen on '{listen}': {error}"))?;

            print_version();
            println!("bucket: {bucket_url}");
            println!("listening on http://{listen}");
            println!("openapi: http://{listen}/api/openapi.json");
            println!("docs: http://{listen}/api/docs");

            tokio::select! {
                result = ruse_hyper::serve(listener, router) => result?,
                signal = tokio::signal::ctrl_c() => {
                    signal.map_err(|error| format!("could not listen for Ctrl-C: {error}"))?;
                    println!("shutting down");
                }
            }

            Ok::<(), Error>(())
        })?;

    // Flush any queued spans before the process exits.
    drop(telemetry);

    Ok(())
}

/// Read an environment variable, treating unset, blank and non-UTF-8 as absent.
fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
