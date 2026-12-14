//! The Mattrax HTTP API.
//!
//! Endpoint definitions live here so they can be documented, reused by clients
//! and checked as a whole; the implementations live in `mttx-server`.

use ruse::{Endpoint, GroupDef, response};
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

/// The body of `GET /health`.
#[derive(Debug, Serialize, Type)]
pub struct Health {
    /// Always `"ok"`.
    pub status: String,
    /// Version of the running server.
    pub version: String,
}

/// `GET /health`: report that the server is running.
pub const GET_HEALTH: Endpoint<(), response::Ok<Health>, (), System> =
    Endpoint::get("getHealth", "/health")
        .annotate(OpenAPI::Summary("Health"))
        .annotate(OpenAPI::Description("Check that the server is alive"));
