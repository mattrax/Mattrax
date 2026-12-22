//! mattrax serve: run the HTTP server against a storage backend.

use std::env;
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lexopt::prelude::*;
use mttx_api_backend::{
    ApiState, android_admin, apple_device, auth_ui, enrollment, management, oauth, purge, router,
    sso, validate_access_control, worker,
};
use mttx_depot::Depot;
use mttx_storage::Storage;
use ruse::{
    Body, Compression, Endpoint, ErasedEndpoint, Input, Response, Responses, Router, ServerFuture,
    ServerLayer, ServerRequest, StatusCode, status,
};
use ruse_openapi::{ExternalDocs, OpenAPI};
use ruse_static::{ConditionalHeaders, EntityHeaders, StaticAssets};

use super::{Command, print_command_help};
use crate::error::{Error, Usage};

/// Base directory for default local data paths.
#[cfg(debug_assertions)]
const DEFAULT_DATA_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data");
#[cfg(not(debug_assertions))]
const DEFAULT_DATA_DIR: &str = "/opt/mattrax";

pub const COMMAND: Command = Command {
    name: "serve",
    about: "Serve the HTTP API backed by file storage",
    usage: "mattrax serve [--listen <addr>] [--data-dir <path>] [<storage-url>]",
    run,
};

/// Let CloudFront serve responses from its edge cache for a minute, then
/// serve stale while it revalidates in the background. Browsers still
/// revalidate every time (`max-age=0`), so they get a fast `304 Not Modified`
/// from the edge while the ETag stays authoritative.
const SHARED_REVALIDATE_CACHE: &str =
    "public, max-age=0, s-maxage=60, stale-while-revalidate=86400, stale-if-error=86400";

struct SecurityHeaders;

impl ServerLayer for SecurityHeaders {
    fn wrap(
        &self,
        _endpoint: Option<&ErasedEndpoint>,
        request: &ServerRequest,
        next: ServerFuture,
    ) -> ServerFuture {
        let path = request.uri().path().to_owned();
        Box::pin(async move {
            let mut response = next.await;
            let headers = response.headers_mut();
            headers
                .entry(http::header::X_CONTENT_TYPE_OPTIONS)
                .or_insert_with(|| http::HeaderValue::from_static("nosniff"));
            headers
                .entry(http::header::REFERRER_POLICY)
                .or_insert_with(|| http::HeaderValue::from_static("no-referrer"));
            headers
                .entry(http::HeaderName::from_static("x-frame-options"))
                .or_insert_with(|| http::HeaderValue::from_static("DENY"));
            headers
                .entry(http::HeaderName::from_static("x-robots-tag"))
                .or_insert_with(|| http::HeaderValue::from_static("noindex"));
            headers
                .entry(http::header::CONTENT_SECURITY_POLICY)
                .or_insert_with(|| {
                    http::HeaderValue::from_static(
                        "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; font-src 'self' data:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
                    )
                });
            if path == "/api/docs" || path == "/api/openapi.json" {
                headers.insert(
                    http::header::CACHE_CONTROL,
                    http::HeaderValue::from_static(SHARED_REVALIDATE_CACHE),
                );
            } else {
                headers
                    .entry(http::header::CACHE_CONTROL)
                    .or_insert_with(|| http::HeaderValue::from_static("no-store"));
            }
            response
        })
    }
}

/// The built auth UI, served from disk in debug builds and embedded in release
/// builds.
fn static_assets() -> StaticAssets {
    ruse_static::bundled!(web)
        .exclude_prefix("/oauth")
        .exclude_prefix("/auth")
        .exclude_prefix("/mdm")
}

/// GET /: send visitors to the sign-in UI.
///
/// Registered after the document is generated, so the redirect is not part of
/// the API contract.
fn root() -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<302>, ()>>::get("getRoot", "/")
        .responses(
            Response::<status::Code<302>, ()>::new()
                .header("location", "/login")
                .no_content(),
        )
        .handle(|_request| async { Ok(Responses::new(())) })
}

/// The web UI's document with its runtime configuration embedded.
///
/// It is built once at startup because the configuration only changes when the
/// server restarts. Embedding it means the UI knows whether analytics are
/// enabled without a request of its own.
struct UiDocument {
    body: Vec<u8>,
    etag: String,
}

/// Builds the SPA document with the runtime configuration embedded.
///
/// `analytics` is true only in Mattrax Cloud mode, where the server proxies
/// PostHog. The web UI loads PostHog only when it is set.
async fn ui_document(assets: &StaticAssets, cloud: bool) -> Result<UiDocument, Error> {
    let request = http::Request::get("/")
        .body(Body::empty())
        .expect("a GET request for / is valid");
    let response = assets.serve(&request);
    if response.status() != StatusCode::OK {
        return Err("the bundled web UI has no index.html".into());
    }
    let bytes = response
        .into_body()
        .collect()
        .await
        .map_err(|error| format!("could not read the web UI's index.html: {error}"))?;
    let html = std::str::from_utf8(&bytes).map_err(|_| "the web UI's index.html is not UTF-8")?;
    let config = serde_json::json!({ "analytics": cloud });
    let script =
        format!(r#"<script type="application/json" id="mattrax-config">{config}</script>"#);
    let Some((head, rest)) = html.split_once("</head>") else {
        return Err("the web UI's index.html has no </head>".into());
    };
    let body = format!("{head}{script}</head>{rest}").into_bytes();
    let etag = ruse_static::etag(&body);
    Ok(UiDocument { body, etag })
}

/// Whether a response is the SPA document, which is the only HTML in the
/// bundle.
fn is_ui_document(response: &http::Response<Body>) -> bool {
    if !matches!(response.status(), StatusCode::OK | StatusCode::NOT_MODIFIED) {
        return false;
    }
    response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .or_else(|| {
            response
                .extensions()
                .get::<ruse::NotModifiedContentType>()
                .map(|content_type| &content_type.0)
        })
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"))
}

/// Serves the SPA document, revalidating it against the `ETag` of the injected
/// body rather than the one of the file it came from.
fn ui_document_response(
    request: &http::Request<Body>,
    document: &UiDocument,
) -> http::Response<Body> {
    let not_modified =
        EntityHeaders::new(document.etag.clone()).matches(&conditional_headers(request.headers()));
    let mut response = if not_modified {
        http::Response::new(Body::empty())
    } else {
        let head = request.method() == http::Method::HEAD;
        let mut response = http::Response::new(if head {
            Body::empty()
        } else {
            Body::from(document.body.clone())
        });
        if head {
            response.headers_mut().insert(
                http::header::CONTENT_LENGTH,
                http::HeaderValue::from(document.body.len()),
            );
        }
        response
    };
    let headers = response.headers_mut();
    headers.insert(
        http::header::CACHE_CONTROL,
        http::HeaderValue::from_static(SHARED_REVALIDATE_CACHE),
    );
    headers.insert(
        http::header::ETAG,
        http::HeaderValue::from_str(&document.etag).expect("an ETag is a valid header value"),
    );
    if not_modified {
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
            .extensions_mut()
            .insert(ruse::NotModifiedContentType(
                http::HeaderValue::from_static("text/html; charset=utf-8"),
            ));
    } else {
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/html; charset=utf-8"),
        );
    }
    response
}

/// The request's `If-None-Match` values, for revalidating a fixed
/// representation.
fn conditional_headers(headers: &http::HeaderMap) -> ConditionalHeaders {
    let values: Vec<String> = headers
        .get_all(http::header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_owned))
        .collect();
    ConditionalHeaders {
        if_none_match: (!values.is_empty()).then_some(values),
    }
}

/// GET /.well-known/mattrax-android-enrollment: public tenant discovery.
///
/// Registered after the document is generated, so it is not part of the admin
/// API contract.
fn well_known(state: Arc<ApiState>) -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<200>, Body>>::get(
        "getWellKnownAndroidEnrollment",
        "/.well-known/mattrax-android-enrollment",
    )
    .responses(
        Response::<status::Code<200>, Body>::new().content_type("application/json"),
    )
    .handle(move |request| {
        let state = Arc::clone(&state);
        async move {
            let query = request.raw().uri.query().unwrap_or("");
            let mut domain = None;
            for pair in query.split('&') {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                if key == "domain" {
                    domain = Some(value.replace("%40", "@"));
                }
            }
            let Some(domain) = domain else {
                let response = http::Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .header(http::header::CONTENT_TYPE, "application/problem+json")
                    .body(Body::from(
                        serde_json::json!({"code":"missing-domain","detail":"the domain query parameter is required"}).to_string(),
                    ))
                    .unwrap_or_else(|_| http::Response::new(Body::empty()));
                return Ok(Responses::raw(response));
            };
            match android_admin::discovery_document_for(&state, &domain).await {
                Ok(document) => {
                    let body = serde_json::to_vec(&document).unwrap_or_default();
                    let response = http::Response::builder()
                        .status(StatusCode::OK)
                        .header(http::header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .unwrap_or_else(|_| http::Response::new(Body::empty()));
                    Ok(Responses::raw(response))
                }
                Err(_) => {
                    let response = http::Response::builder()
                        .status(StatusCode::NOT_FOUND)
                        .header(http::header::CONTENT_TYPE, "application/problem+json")
                        .body(Body::from(
                            serde_json::json!({"code":"tenant-not-found","detail":"no tenant is configured for this domain"}).to_string(),
                        ))
                        .unwrap_or_else(|_| http::Response::new(Body::empty()));
                    Ok(Responses::raw(response))
                }
            }
        }
    })
}

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    let mut storage_url_arg = None;
    let mut listen = None;
    let mut data_dir_arg = None;

    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_command_help(&COMMAND);
                println!();
                println!(
                    "The data directory can also be set with MATTRAX_DATA_DIR (default {DEFAULT_DATA_DIR}); it holds the secret key and the default database and storage."
                );
                println!(
                    "The storage URL can also be set with MATTRAX_STORAGE_URL or MATTRAX_BUCKET_URL (default fs://<data-dir>/storage)."
                );
                println!(
                    "The listen address can also be set with MATTRAX_LISTEN_ADDR (default 0.0.0.0:9005)."
                );
                println!(
                    "The restart handoff directory can also be set with MATTRAX_RESTART_STATE_DIR (default <data-dir>/run)."
                );
                println!(
                    "The database URL can also be set with MATTRAX_DATABASE_URL (default sqlite://<data-dir>/mattrax.db)."
                );
                return Ok(());
            }
            Long("data-dir") => {
                let value = parser.value()?.string()?;
                if value.trim().is_empty() {
                    return Err(Usage::new("--data-dir needs a path, e.g. './data'").into());
                }
                data_dir_arg = Some(PathBuf::from(value));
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
                        "storage URL is not valid UTF-8: '{}'",
                        value.to_string_lossy()
                    ))
                })?;

                if storage_url_arg.is_some() {
                    return Err(Usage::new(format!("unexpected argument '{value}'")).into());
                }

                storage_url_arg = Some(value);
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let data_dir = data_dir_arg
        .or_else(|| env_value("MATTRAX_DATA_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));

    let storage_url = storage_url_arg
        .or_else(|| env_value("MATTRAX_STORAGE_URL"))
        .or_else(|| env_value("MATTRAX_BUCKET_URL"))
        .unwrap_or_else(|| default_storage_url(&data_dir));

    let listen = listen
        .or_else(|| env_value("MATTRAX_LISTEN_ADDR"))
        .unwrap_or_else(|| "0.0.0.0:9005".to_owned());

    let database_url =
        env_value("MATTRAX_DATABASE_URL").unwrap_or_else(|| default_database_url(&data_dir));

    let restart_state_dir = env_value("MATTRAX_RESTART_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("run"));

    let telemetry = crate::telemetry::init()?;

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the async runtime: {error}"))?
        .block_on(async {
            let storage: Arc<dyn Storage> = match storage_backend(&storage_url)? {
                StorageBackend::S3 => Arc::new(mttx_storage_s3::S3Storage::from_url(&storage_url)?),
                StorageBackend::Fs => Arc::new(mttx_storage_fs::FsStorage::from_url(&storage_url)?),
            };

            let depot: Arc<dyn Depot> = match depot_backend(&database_url)? {
                DepotBackend::Sqlite => {
                    Arc::new(mttx_depot_sqlite::SqliteDepot::connect(&database_url).await?)
                }
                DepotBackend::Mysql => {
                    Arc::new(mttx_depot_mysql::MysqlDepot::connect(&database_url).await?)
                }
            };

            let state = ApiState::from_env(storage, depot, &data_dir)
                .map_err(|error| format!("server configuration error: {error}"))?;
            tokio::spawn(purge::run(Arc::clone(&state)));
            tokio::spawn(mttx_api_backend::services::run(Arc::clone(&state)));
            tokio::spawn(worker::run(Arc::clone(&state)));
            serve(state, &listen, &restart_state_dir).await
        })?;

    // Flush any queued spans before the process exits.
    drop(telemetry);

    Ok(())
}

fn default_storage_url(data_dir: &Path) -> String {
    format!("fs://{}/storage", data_dir.display())
}

fn default_database_url(data_dir: &Path) -> String {
    format!("sqlite://{}/mattrax.db", data_dir.display())
}

enum StorageBackend {
    S3,
    Fs,
}

fn storage_backend(url: &str) -> Result<StorageBackend, Error> {
    let scheme = url.split_once(':').map(|(scheme, _)| scheme).unwrap_or("");
    match scheme {
        "s3" | "http" | "https" => Ok(StorageBackend::S3),
        "fs" | "file" => Ok(StorageBackend::Fs),
        _ => Err(format!(
            "MATTRAX_STORAGE_URL must start with s3:, http:, https:, fs: or file:, found scheme '{scheme}'"
        )
        .into()),
    }
}

enum DepotBackend {
    Sqlite,
    Mysql,
}

fn depot_backend(url: &str) -> Result<DepotBackend, Error> {
    let scheme = url.split_once(':').map(|(scheme, _)| scheme).unwrap_or("");
    match scheme {
        "sqlite" => Ok(DepotBackend::Sqlite),
        "mysql" => Ok(DepotBackend::Mysql),
        _ => Err(format!(
            "MATTRAX_DATABASE_URL must start with sqlite: or mysql:, found scheme '{scheme}'"
        )
        .into()),
    }
}

async fn serve(state: Arc<ApiState>, listen: &str, restart_state_dir: &Path) -> Result<(), Error> {
    // Fail before opening a socket if either backend is unreachable.
    state
        .storage
        .health()
        .await
        .map_err(|error| format!("storage health check failed: {error}"))?;
    state
        .depot
        .health()
        .await
        .map_err(|error| format!("depot health check failed: {error}"))?;

    let api = router(Arc::clone(&state));
    validate_access_control(&api)
        .map_err(|error| format!("invalid API access declarations: {error}"))?;
    let router = Router::new()
        .group(auth_ui::auth_ui(Arc::clone(&state)))
        .group(enrollment::enrollment(Arc::clone(&state)))
        .group(sso::sso(Arc::clone(&state)))
        .group(oauth::oauth(Arc::clone(&state)))
        .nest("/api/v1", api)
        .annotate(OpenAPI::Summary(
            "Open-source device management for Windows, Apple and Android.",
        ))
        .annotate(OpenAPI::Description(
            "Manage Mattrax tenants, deployments, secrets, files, devices and enrollment. Clients get access tokens through the OAuth 2.1 endpoints."
        ))
        .annotate(OpenAPI::ExternalDocs(&ExternalDocs {
            url: "https://mattrax.app",
            description: Some("Mattrax website"),
        }))
        // One span per request, with OpenTelemetry's HTTP attributes.
        .layer(ruse_tracing::Tracing::new());

    let spec = ruse_openapi::generate(
        &router,
        ruse_openapi::Info::new("Mattrax", mttx_version::version!()),
    )
    .map_err(|error| format!("could not generate the OpenAPI document: {error}"))?;

    let mut router = router
        .layer(SecurityHeaders)
        .layer(Compression::new())
        .with(ruse_openapi::json_endpoint("/api/openapi.json", spec))
        .merge(
            ruse_openapi::scalar::Docs::new("/api/docs", "/api/openapi.json")
                .title("Mattrax API Reference")
                .router(),
        )
        .with(well_known(Arc::clone(&state)))
        .with(root());
    for endpoint in apple_device::routes(Arc::clone(&state)) {
        router = router.with(endpoint);
    }
    let android_state = Arc::clone(&state);
    let android = Router::new().fallback(move |req: http::Request<Body>| {
        let state = Arc::clone(&android_state);
        async move {
            let (parts, body) = req.into_parts();
            let relative = parts
                .uri
                .path_and_query()
                .map(|value| value.as_str().to_owned())
                .unwrap_or_else(|| "/".to_owned());
            let full = format!("/mdm/v1{relative}");
            let Ok(uri) = full.parse::<http::Uri>() else {
                return http::Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from("invalid request URI"))
                    .unwrap_or_else(|_| http::Response::new(Body::empty()));
            };
            let bytes = body.collect().await.unwrap_or_default();
            management::handle_request(&state, &parts.method, &uri, &parts.headers, bytes).await
        }
    });
    router = router.nest("/mdm/v1", android);
    if state.cloud.is_some() {
        router = router.nest(
            mttx_api_backend::analytics::PROXY_PREFIX,
            mttx_api_backend::analytics::proxy(),
        );
    }
    let assets = static_assets();
    let document = ui_document(&assets, state.cloud.is_some()).await?;
    let router = router.fallback(move |request| {
        let mut response = assets.serve(&request);
        if is_ui_document(&response) {
            response = ui_document_response(&request, &document);
        }
        let headers = response.headers_mut();
        if headers.get(http::header::CACHE_CONTROL)
            == Some(&http::HeaderValue::from_static("no-cache"))
        {
            headers.insert(
                http::header::CACHE_CONTROL,
                http::HeaderValue::from_static(SHARED_REVALIDATE_CACHE),
            );
        }
        async move { response }
    });

    // Resolve before the startup banner so a malformed address fails clearly.
    let address = listen
        .to_socket_addrs()
        .map_err(|error| format!("could not resolve listen address '{listen}': {error}"))?
        .next()
        .ok_or_else(|| format!("listen address '{listen}' did not resolve"))?;

    println!(
        "Started Mattrax({}) using {} {}, listening on {address}",
        mttx_version::version!(),
        state.storage.kind(),
        state.depot.kind(),
    );
    println!("listening on http://{listen}");
    println!("docs: http://{listen}/api/docs");

    ruse_hyper::serve(
        ruse_restart::handoff(address).state_dir(restart_state_dir),
        router,
    )
    .graceful_shutdown(shutdown_signal())
    .upgrades(ruse_hyper::UpgradeDrain::Timeout(Duration::from_secs(10)))
    .connection_timeout(Duration::from_secs(30))
    .await
    .map_err(|error| format!("server failed on '{listen}': {error}").into())
}

/// Resolves on Ctrl-C or SIGTERM and starts a graceful drain.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    println!("shutting down");
}

/// Read an environment variable, treating unset, blank and non-UTF-8 as absent.
fn env_value(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
