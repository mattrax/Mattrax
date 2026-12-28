//! mattrax serve: run the HTTP server against a storage backend.

use std::net::ToSocketAddrs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use lexopt::prelude::*;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::hosts::{Hosts, allows_path};
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::Seams;
use mttx_api_backend::{
    ApiState, app_router, management, purge, sweep, validate_app_access, worker,
};
use mttx_depot::Depot;
use mttx_egress::ReqwestEgress;
use mttx_storage::Storage;
use ruse::{
    Body, Compression, Endpoint, ErasedEndpoint, Input, Response, Responses, Router, ServerFuture,
    ServerLayer, ServerRequest, StatusCode, status,
};
use ruse_openapi::OpenAPI;
use ruse_static::{ConditionalHeaders, EntityHeaders, StaticAssets};

use super::{Command, print_command_help};
use crate::error::{Error, Usage};

/// The debug-build data directory. Release builds use `/opt/mattrax` inside
/// `Settings::from_env`.
const DEBUG_DATA_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data");

pub const COMMAND: Command = Command {
    name: "serve",
    about: "Serve the HTTP API; settings come from environment variables",
    usage: "mattrax serve",
    run,
};

/// Let CloudFront serve responses from its edge cache for a minute, then
/// serve stale while it revalidates in the background. Browsers still
/// revalidate every time (`max-age=0`), so they get a fast `304 Not Modified`
/// from the edge while the ETag stays authoritative.
const SHARED_REVALIDATE_CACHE: &str =
    "public, max-age=0, s-maxage=60, stale-while-revalidate=86400, stale-if-error=86400";

/// The OpenAPI documents and their Scalar pages, which are the responses that may be shared.
const SPEC_PATHS: [&str; 4] = [
    "/api/docs",
    "/api/docs/internal",
    "/api/openapi.json",
    "/api/openapi.internal.json",
];

/// Answers a tenant's own hostname with its device routes only: anything else is a
/// `404`, so the admin UI and API exist on the public host alone.
struct TenantHosts(Hosts);

impl ServerLayer for TenantHosts {
    fn wrap(
        &self,
        _endpoint: Option<&ErasedEndpoint>,
        request: &ServerRequest,
        next: ServerFuture,
    ) -> ServerFuture {
        let host = request
            .headers()
            .get(http::header::HOST)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
            .or_else(|| {
                request
                    .uri()
                    .authority()
                    .map(|authority| authority.as_str().to_owned())
            })
            .unwrap_or_default();
        if allows_path(&self.0.classify(&host), request.uri().path()) {
            return next;
        }
        Box::pin(async {
            http::Response::builder()
                .status(StatusCode::NOT_FOUND)
                .header(http::header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap_or_else(|_| http::Response::new(Body::empty()))
        })
    }
}

/// The public docs page, which shows the internal operations in development builds too.
const PUBLIC_DOCS_PATH: &str = "/api/docs";

/// The page with every operation, which `/api/docs?internal` redirects to.
const INTERNAL_DOCS_PATH: &str = "/api/docs/internal";

/// The document the public docs page reads. Development builds read the full
/// document, so the page shows internal operations there.
fn public_docs_spec_url(development: bool) -> &'static str {
    if development {
        "/api/openapi.internal.json"
    } else {
        "/api/openapi.json"
    }
}

/// Whether a request asks the public docs page for the internal reference: it
/// has an `internal` query key, whatever its value.
fn asks_for_internal_docs(path: &str, query: Option<&str>) -> bool {
    path == PUBLIC_DOCS_PATH
        && query.is_some_and(|query| {
            query
                .split('&')
                .any(|pair| pair.split_once('=').map_or(pair, |(key, _)| key) == "internal")
        })
}

/// Sends `/api/docs?internal` to the internal docs page. The redirect is never
/// shared-cacheable, so the edge can't serve it for a plain `/api/docs`.
struct InternalDocsRedirect;

impl ServerLayer for InternalDocsRedirect {
    fn wrap(
        &self,
        _endpoint: Option<&ErasedEndpoint>,
        request: &ServerRequest,
        next: ServerFuture,
    ) -> ServerFuture {
        if !asks_for_internal_docs(request.uri().path(), request.uri().query()) {
            return next;
        }
        Box::pin(async {
            http::Response::builder()
                .status(StatusCode::TEMPORARY_REDIRECT)
                .header(http::header::LOCATION, INTERNAL_DOCS_PATH)
                .header(http::header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap_or_else(|_| http::Response::new(Body::empty()))
        })
    }
}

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
                .or_insert_with(|| http::HeaderValue::from_static("same-origin"));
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
                        "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; font-src 'self' data:; frame-ancestors 'none'; base-uri 'self'",
                    )
                });
            if SPEC_PATHS.contains(&path.as_str()) {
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
    #[cfg(debug_assertions)]
    let assets = StaticAssets::disk(concat!(env!("CARGO_MANIFEST_DIR"), "/web/dist"));
    #[cfg(not(debug_assertions))]
    let assets = ruse_static::bundled!(web);
    assets
        .exclude_prefix("/oauth")
        .exclude_prefix("/auth")
        .exclude_prefix("/mdm")
        .exclude_prefix("/internal")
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
/// `analytics` is `MATTRAX_ANALYTICS=on`, where the server proxies PostHog. The
/// web UI loads PostHog only when it is set.
async fn ui_document(assets: &StaticAssets, analytics: bool) -> Result<UiDocument, Error> {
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
    let config = serde_json::json!({ "analytics": analytics });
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

/// Serves an OpenAPI document at `path` under its own operation `id`, revalidating it by `ETag` as the
/// generated document endpoint does.
fn spec_endpoint(id: &'static str, path: &'static str, spec: ruse_openapi::Spec) -> ErasedEndpoint {
    let bytes = Arc::new(
        serde_json::to_vec(spec.as_value()).expect("a generated document is always serializable"),
    );
    let etag = ruse_static::etag(bytes.as_slice());
    Endpoint::<Input, Response<status::Code<200>, Body>>::get(id, path)
        .annotate(OpenAPI::Exclude(true))
        .responses(Response::<status::Code<200>, Body>::new().content_type("application/json"))
        .handle(move |request| {
            let not_modified = EntityHeaders::new(etag.clone())
                .matches(&conditional_headers(&request.raw().headers));
            let bytes = Arc::clone(&bytes);
            let etag = etag.clone();
            async move {
                let mut response = http::Response::new(if not_modified {
                    Body::empty()
                } else {
                    Body::from(bytes.to_vec())
                });
                if not_modified {
                    *response.status_mut() = StatusCode::NOT_MODIFIED;
                }
                let headers = response.headers_mut();
                headers.insert(
                    http::header::ETAG,
                    http::HeaderValue::from_str(&etag).expect("an ETag is a valid header value"),
                );
                if !not_modified {
                    headers.insert(
                        http::header::CONTENT_TYPE,
                        http::HeaderValue::from_static("application/json"),
                    );
                }
                Ok(Responses::raw(response))
            }
        })
}

fn run(parser: &mut lexopt::Parser) -> Result<(), Error> {
    if let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_command_help(&COMMAND);
                println!();
                println!(
                    "Settings come only from environment variables; see .env.example and docs/self-hosting.md."
                );
                return Ok(());
            }
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }

    let settings = Settings::from_env(Path::new(DEBUG_DATA_DIR))?;

    mttx_api_backend::install_tls_provider();
    let telemetry = crate::telemetry::init()?;

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the async runtime: {error}"))?
        .block_on(async {
            let storage: Arc<dyn Storage> = match storage_backend(&settings.storage_url)? {
                StorageBackend::S3 => {
                    Arc::new(mttx_storage_s3::S3Storage::from_url(&settings.storage_url)?)
                }
                StorageBackend::Fs => {
                    Arc::new(mttx_storage_fs::FsStorage::from_url(&settings.storage_url)?)
                }
            };

            let user_agent = concat!("mattrax/", env!("CARGO_PKG_VERSION"));
            let egress = if settings.unsafe_egress {
                ReqwestEgress::unrestricted(user_agent)
            } else {
                ReqwestEgress::new(user_agent)
            }
            .map_err(|error| format!("could not start outbound HTTP: {error}"))?;
            let seams = Seams::production(Arc::new(egress));
            let depot =
                Arc::new(Depot::connect(&settings.database_url, Arc::clone(&seams.clock)).await?);
            let crypto = SecretCrypto::from_settings(&settings, Arc::clone(&seams.entropy))
                .map_err(|error| format!("server configuration error: {error}"))?;
            let state = ApiState::new(&settings, storage, depot, crypto, seams).await?;
            tokio::spawn(purge::run(Arc::clone(&state)));
            tokio::spawn(mttx_api_backend::services::run(Arc::clone(&state)));
            tokio::spawn(worker::run(Arc::clone(&state)));
            tokio::spawn(sweep::run(Arc::clone(&state)));
            serve(state, &settings.listen_addr, &settings.restart_state_dir).await
        })?;

    // Flush any queued spans before the process exits.
    drop(telemetry);

    Ok(())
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

    validate_app_access(Arc::clone(&state))
        .map_err(|error| format!("invalid API access declarations: {error}"))?;
    let router = app_router(Arc::clone(&state))
        // One span per request, with OpenTelemetry's HTTP attributes.
        .layer(ruse_tracing::Tracing::new())
        .layer(SecurityHeaders)
        .layer(Compression::new())
        .layer(InternalDocsRedirect)
        .layer(TenantHosts(state.hosts().clone()));

    let spec = ruse_openapi::generate(
        &router,
        ruse_openapi::Info::new("Mattrax", mttx_version::version!()),
    )
    .map_err(|error| format!("could not generate the OpenAPI document: {error}"))?;
    let public_spec = ruse_openapi::generate(
        &app_router(Arc::clone(&state))
            .annotate(OpenAPI::Transform(mttx_api::openapi::hide_internal)),
        ruse_openapi::Info::new("Mattrax", mttx_version::version!()),
    )
    .map_err(|error| format!("could not generate the public OpenAPI document: {error}"))?;

    let mut router = router
        .with(spec_endpoint(
            "getOpenApiDocument",
            "/api/openapi.json",
            public_spec,
        ))
        .with(spec_endpoint(
            "getInternalOpenApiDocument",
            "/api/openapi.internal.json",
            spec,
        ))
        .merge(
            ruse_openapi::scalar::Docs::new(
                PUBLIC_DOCS_PATH,
                public_docs_spec_url(cfg!(debug_assertions)),
            )
            .title("Mattrax API Reference")
            .router(),
        )
        .merge(
            ruse_openapi::scalar::Docs::new(INTERNAL_DOCS_PATH, "/api/openapi.internal.json")
                .title("Mattrax Internal API Reference")
                .router(),
        );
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
    if state.settings.analytics {
        router = router.nest(
            mttx_api_backend::analytics::PROXY_PREFIX,
            mttx_api_backend::analytics::proxy(Arc::clone(&state)),
        );
    }
    let assets = static_assets();
    let document = ui_document(&assets, state.settings.analytics).await?;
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
            biased;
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
