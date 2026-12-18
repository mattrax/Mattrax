use super::{Command, env_value, option_value, print_command_help};
use crate::error::{Error, Usage};
use lexopt::prelude::*;
use mttx_api_backend::{
    ApiState, android_admin, apple_device, auth_ui, enrollment, management, oauth, purge, router,
    sso, validate_access_control, worker,
};
use mttx_depot::Depot;
use mttx_storage::Storage;
use ruse::{
    Body, Endpoint, ErasedEndpoint, Input, Response, Responses, Router, ServerFuture, ServerLayer,
    ServerRequest, StatusCode, status,
};
use ruse_openapi::{ExternalDocs, OpenAPI};
use ruse_static::StaticAssets;
use std::path::PathBuf;
use std::sync::Arc;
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
            let static_headers = [
                (http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (http::header::REFERRER_POLICY, "no-referrer"),
                (http::HeaderName::from_static("x-frame-options"), "DENY"),
            ];
            for (name, value) in static_headers {
                headers
                    .entry(name)
                    .or_insert_with(|| http::HeaderValue::from_static(value));
            }
            headers.entry(http::header::CONTENT_SECURITY_POLICY).or_insert_with(|| {
                http::HeaderValue::from_static("default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; connect-src 'self'; font-src 'self' data:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'")
            });
            let auth_path = path == "/enroll"
                || ["/auth", "/oauth", "/enroll/"]
                    .iter()
                    .any(|prefix| path.starts_with(prefix));
            if auth_path {
                headers
                    .entry(http::header::CACHE_CONTROL)
                    .or_insert_with(|| http::HeaderValue::from_static("no-store"));
            }
            response
        })
    }
}
fn static_assets() -> StaticAssets {
    ruse_static::bundled!(web)
        .exclude_prefix("/oauth")
        .exclude_prefix("/auth")
        .exclude_prefix("/mdm")
}
fn root() -> ErasedEndpoint {
    let response = Response::<status::Code<302>, ()>::new()
        .header("location", "/login")
        .no_content();
    Endpoint::<Input, Response<status::Code<302>, ()>>::get("getRoot", "/")
        .responses(response)
        .handle(|_request| async { Ok(Responses::new(())) })
}
fn well_known(state: Arc<ApiState>) -> ErasedEndpoint {
    Endpoint::<Input, Response<status::Code<200>, Body>>::get("getWellKnownAndroidEnrollment", "/.well-known/mattrax-android-enrollment")
        .responses(Response::<status::Code<200>, Body>::new().content_type("application/json"))
        .handle(move |request| {
            let state = Arc::clone(&state);
            async move {
                let query = request.raw().uri.query().unwrap_or("");
                let domain = query.split('&').find_map(|pair| {
                    let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                    (key == "domain").then(|| value.replace("%40", "@"))
                });
                let raw_response = |status: StatusCode, content_type: &str, body: String| {
                    let response = http::Response::builder().status(status).header(http::header::CONTENT_TYPE, content_type)
                        .body(Body::from(body)).unwrap_or_else(|_| http::Response::new(Body::empty()));
                    Ok(Responses::raw(response))
                };
                let Some(domain) = domain else {
                    return raw_response(StatusCode::BAD_REQUEST, "application/problem+json",
                        serde_json::json!({"code":"missing-domain","detail":"the domain query parameter is required"}).to_string());
                };
                match android_admin::discovery_document_for(&state, &domain).await {
                    Ok(document) => raw_response(StatusCode::OK, "application/json",
                        serde_json::to_string(&document).unwrap_or_default()),
                    Err(_) => raw_response(StatusCode::NOT_FOUND, "application/problem+json",
                        serde_json::json!({"code":"tenant-not-found","detail":"no tenant is configured for this domain"}).to_string()),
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
                    "The database URL can also be set with MATTRAX_DATABASE_URL (default sqlite://<data-dir>/mattrax.db)."
                );
                return Ok(());
            }
            Long("data-dir") => {
                let value = option_value(parser, "--data-dir needs a path, e.g. './data'")?;
                data_dir_arg = Some(PathBuf::from(value));
            }
            Long("listen") => {
                listen = Some(option_value(
                    parser,
                    "--listen needs an address and port, e.g. '0.0.0.0:9005'",
                )?);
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
        .unwrap_or_else(|| format!("fs://{}/storage", data_dir.display()));
    let listen = listen
        .or_else(|| env_value("MATTRAX_LISTEN_ADDR"))
        .unwrap_or_else(|| "0.0.0.0:9005".to_owned());
    let database_url = env_value("MATTRAX_DATABASE_URL")
        .unwrap_or_else(|| format!("sqlite://{}/mattrax.db", data_dir.display()));
    let telemetry = crate::telemetry::init()?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the async runtime: {error}"))?
        .block_on(async {
            let scheme = storage_url.split_once(':').map(|(s, _)| s).unwrap_or("");
            let storage: Arc<dyn Storage> = match scheme {
                "s3" | "http" | "https" => Arc::new(mttx_storage_s3::S3Storage::from_url(&storage_url)?),
                "fs" | "file" => Arc::new(mttx_storage_fs::FsStorage::from_url(&storage_url)?),
                _ => return Err(format!("MATTRAX_STORAGE_URL must start with s3:, http:, https:, fs: or file:, found scheme '{scheme}'").into()),
            };
            let scheme = database_url.split_once(':').map(|(s, _)| s).unwrap_or("");
            let depot: Arc<dyn Depot> = match scheme {
                "sqlite" => Arc::new(mttx_depot_sqlite::SqliteDepot::connect(&database_url).await?),
                "mysql" => Arc::new(mttx_depot_mysql::MysqlDepot::connect(&database_url).await?),
                _ => return Err(format!("MATTRAX_DATABASE_URL must start with sqlite: or mysql:, found scheme '{scheme}'").into()),
            };
            let state = ApiState::from_env(storage, depot, &data_dir)
                .map_err(|error| format!("server configuration error: {error}"))?;
            let management_tls = management::build_tls(&state).await?;
            {
                let state = Arc::clone(&state);
                let tls = management_tls.clone();
                tokio::spawn(async move {
                    if let Err(error) = management::serve(state, tls).await {
                        eprintln!("android management listener stopped: {error}");
                    }
                });
            }
            tokio::spawn(purge::run(Arc::clone(&state)));
            tokio::spawn(worker::run(Arc::clone(&state), Some(management_tls)));
            serve(state, &listen).await
        })?;
    drop(telemetry);
    Ok(())
}
async fn serve(state: Arc<ApiState>, listen: &str) -> Result<(), Error> {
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
        .annotate(OpenAPI::Summary("Open-source device management for Windows, Apple and Android."))
        .annotate(OpenAPI::Description("Manage Mattrax tenants, deployments, secrets, files, devices and enrollment. Clients get access tokens through the OAuth 2.1 endpoints."))
        .annotate(OpenAPI::ExternalDocs(&ExternalDocs { url: "https://mattrax.app", description: Some("Mattrax website") }))
        .layer(ruse_tracing::Tracing::new());
    let spec = ruse_openapi::generate(
        &router,
        ruse_openapi::Info::new("Mattrax", mattrax_version::version!()),
    )
    .map_err(|error| format!("could not generate the OpenAPI document: {error}"))?;
    let mut router = router
        .layer(SecurityHeaders)
        .with(ruse_openapi::json_endpoint("/api/openapi.json", spec))
        .merge(ruse_openapi::scalar::docs("/api/docs", "/api/openapi.json"))
        .with(well_known(Arc::clone(&state)))
        .with(root());
    for endpoint in apple_device::routes(Arc::clone(&state)) {
        router = router.with(endpoint);
    }
    let router = static_assets().attach(router);
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|error| format!("could not listen on '{listen}': {error}"))?;
    println!(
        "Started Mattrax({}) using {} {}, listening at http://{listen}",
        mattrax_version::version!(),
        state.storage.kind(),
        state.depot.kind()
    );
    println!("listening on http://{listen}");
    println!("login: http://{listen}/login");
    println!("docs: http://{listen}/api/docs");
    tokio::select! {
        result = ruse_hyper::serve(listener, router) => result?,
        signal = tokio::signal::ctrl_c() => {
            signal.map_err(|error| format!("could not listen for Ctrl-C: {error}"))?;
            println!("shutting down");
        }
    }
    Ok(())
}
