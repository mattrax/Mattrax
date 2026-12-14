//! `mattrax serve`: run the HTTP server against an S3-compatible bucket.

use std::env;

use lexopt::prelude::*;
use ruse::{Endpoint, ErasedEndpoint, Response, Responses, Router, status};
use ruse_openapi::{ExternalDocs, OpenAPI};

use super::{Command, print_command_help, print_version};
use crate::error::{Error, Usage};

/// Environment variables that fill in what the command line leaves out.
const BUCKET_ENV: &str = "MATTRAX_BUCKET_URL";
const LISTEN_ENV: &str = "MATTRAX_LISTEN_ADDR";

/// Used when neither `--listen` nor [`LISTEN_ENV`] is set.
const DEFAULT_LISTEN: &str = "0.0.0.0:9005";

/// Fills `info.summary` in the generated OpenAPI document.
const SUMMARY: &str =
    "Open device management infrastructure for Apple, Windows, Android, and Linux fleets.";

/// Fills the document's `externalDocs`.
const EXTERNAL_DOCS: ExternalDocs = ExternalDocs {
    url: "https://mattrax.app",
    description: Some("Mattrax website"),
};

/// Every API route is mounted under this versioned prefix.
const API_PREFIX: &str = "/api/v1";

/// The generated `OpenAPI` document.
const OPENAPI_JSON: &str = "/api/openapi.json";

/// The Scalar API reference.
const DOCS: &str = "/api/docs";

/// `GET /`: send visitors to the API reference until there is a landing page.
///
/// Registered after the document is generated, so the redirect is not part of
/// the API contract.
const GET_ROOT: Endpoint<(), Response<status::Code<302>, ()>> = Endpoint::get("getRoot", "/")
    .responses(
        Response::<status::Code<302>, ()>::new()
            .header("location", DOCS)
            .no_content(),
    );

fn root() -> ErasedEndpoint {
    GET_ROOT.handle(|_request| async { Ok(Responses::new(())) })
}

pub const COMMAND: Command = Command {
    name: "serve",
    about: "Serve the HTTP API backed by an S3-compatible bucket",
    usage: "mattrax serve [--listen <addr>] [<bucket-url>]",
    run,
};

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut bucket = None;
    let mut listen = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_command_help(&COMMAND);
                println!();
                println!("The bucket URL can also be set with {BUCKET_ENV}.");
                println!(
                    "The listen address can also be set with {LISTEN_ENV} (default {DEFAULT_LISTEN})."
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

    let bucket = bucket.or_else(|| env_value(BUCKET_ENV)).ok_or_else(|| {
        Usage::new(format!(
            "no S3 bucket configured; pass it as an argument (`mattrax serve <bucket-url>`) or set {BUCKET_ENV}"
        ))
    })?;

    let listen = listen
        .or_else(|| env_value(LISTEN_ENV))
        .unwrap_or_else(|| DEFAULT_LISTEN.to_owned());

    let telemetry = crate::telemetry::init()?;

    let router = Router::new()
        .nest(API_PREFIX, Router::new().group(mttx_server::system()))
        .annotate(OpenAPI::Summary(SUMMARY))
        .annotate(OpenAPI::ExternalDocs(&EXTERNAL_DOCS))
        // One span per request, with OpenTelemetry's HTTP attributes.
        .layer(ruse_tracing::Tracing::new());

    let spec = ruse_openapi::generate(
        &router,
        ruse_openapi::Info::new("Mattrax", env!("CARGO_PKG_VERSION")),
    )
    .map_err(|error| format!("could not generate the OpenAPI document: {error}"))?;

    let router = router
        .with(ruse_openapi::json_endpoint(OPENAPI_JSON, spec))
        .merge(ruse_openapi::scalar::docs(DOCS, OPENAPI_JSON))
        .with(root());

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the async runtime: {error}"))?
        .block_on(async {
            // Bind first so a bad address fails before the startup banner.
            let listener = tokio::net::TcpListener::bind(&listen)
                .await
                .map_err(|error| format!("could not listen on '{listen}': {error}"))?;

            print_version();
            println!("bucket: {bucket}");
            println!("listening on http://{listen}");
            println!("openapi: http://{listen}{OPENAPI_JSON}");
            println!("docs: http://{listen}{DOCS}");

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
