//! The Mattrax HTTP API.
//!
//! Endpoint definitions live here so they can be documented, reused by clients
//! and checked as a whole; the implementations live in `mttx-api-backend`.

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

/// Overall health of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    /// Everything is healthy.
    Ok,
    /// At least one dependency is unhealthy.
    Degraded,
}

/// Health of a single server dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ComponentStatus {
    /// The dependency is healthy.
    Ok,
    /// The dependency is unhealthy.
    Unavailable,
}

/// Semantic version of the running server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Type)]
pub struct Version {
    /// Major version.
    pub major: u64,
    /// Minor version.
    pub minor: u64,
    /// Patch version.
    pub patch: u64,
}

impl Version {
    /// Parse a major.minor.patch version, ignoring pre-release and build suffixes.
    pub fn parse(value: &str) -> Option<Self> {
        let core = value.split(['-', '+']).next()?;
        let mut parts = core.split('.');

        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;

        if parts.next().is_some() {
            return None;
        }

        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

/// The body of a healthy `GET /health`.
#[derive(Debug, Serialize, Type)]
pub struct Health {
    /// Overall server health.
    pub status: HealthStatus,
    /// Version of the running server.
    pub version: Version,
    /// The file storage's state.
    pub storage: ComponentStatus,
    /// The storage depot's state.
    pub depot: ComponentStatus,
}

/// The body of an unhealthy `GET /health`.
#[derive(Debug, Serialize, Type)]
pub struct Unhealthy {
    /// Overall server health.
    pub status: HealthStatus,
    /// Version of the running server.
    pub version: Version,
    /// The file storage's state.
    pub storage: ComponentStatus,
    /// The storage depot's state.
    pub depot: ComponentStatus,
    /// Why the storage or depot check failed.
    pub error: String,
}

impl HttpStatus for Unhealthy {
    const STATUS: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
}

/// `GET /health`: report that the server, its storage and its depot are healthy.
pub const GET_HEALTH: Endpoint<(), response::Ok<Health>, response::Of<Unhealthy>, System> =
    Endpoint::get("getHealth", "/health")
        .annotate(OpenAPI::Summary("Health"))
        .annotate(OpenAPI::Description("Check that the server is alive"));
