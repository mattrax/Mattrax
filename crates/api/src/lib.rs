//! The Mattrax HTTP API.
//!
//! Endpoint definitions live here so they can be documented, reused by clients
//! and checked as a whole; the implementations live in `mttx-server`.

use ruse::{Endpoint, GroupDef, HttpStatus, StatusCode, response};
use ruse_openapi::OpenAPI;
use serde::Serialize;
use specta::Type;

/// The `System` tag: health and status endpoints.
#[derive(Debug)]
pub struct System;

impl GroupDef for System {
    const ID: &'static str = "System";
    /// Keep operation ids unprefixed, e.g. `getHealth` rather than
    /// `System.getHealth`.
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The body of a healthy `GET /health`.
#[derive(Debug, Serialize, Type)]
pub struct Health {
    /// Always `"ok"`.
    pub status: String,
    /// Version of the running server.
    pub version: String,
    /// The S3 bucket's state.
    pub bucket: String,
}

/// The body of an unhealthy `GET /health`.
#[derive(Debug, Serialize, Type)]
pub struct Unhealthy {
    /// Always `"degraded"`.
    pub status: String,
    /// Version of the running server.
    pub version: String,
    /// The S3 bucket's state.
    pub bucket: String,
    /// Why the bucket check failed.
    pub error: String,
}

impl HttpStatus for Unhealthy {
    const STATUS: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
}

/// `GET /health`: report that the server and its bucket are healthy.
pub const GET_HEALTH: Endpoint<(), response::Ok<Health>, response::Of<Unhealthy>, System> =
    Endpoint::get("getHealth", "/health")
        .annotate(OpenAPI::Summary("Health"))
        .annotate(OpenAPI::Description("Check that the server is alive"));
