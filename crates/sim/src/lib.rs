//! A deterministic, in-process Mattrax world for system tests.
//!
//! The world runs two to three server replicas on one in-memory depot, with
//! the real router, a virtual clock, seeded entropy and no network. People
//! (`Actor`) take actions; after every step the world checks its properties
//! through the same request path a client uses. A failing trial shrinks to a
//! short trace, which is recorded and replays under `cargo test`.
//!
//! See `plans/refactor/13-testing.md`.

mod apple;
mod audit;
mod ci;
mod cli;
mod cloud;
mod config;
pub mod creators;
mod ctx;
mod dispatch;
mod dns;
mod drafts;
mod env;
mod failure;
mod fake_services;
mod faults;
mod goals;
mod grants;
mod idp;
mod judge;
mod lifecycle;
pub mod model;
mod net;
mod people;
mod properties;
mod race;
mod request;
mod saml;
mod seams;
mod services;
pub mod tear;
mod tenant;
pub mod trace;
pub mod trial;
mod util;
pub mod world;

pub use config::{Provider, REPLICAS, ServicesMode, WorldConfig};
pub use creators::Creator;
pub use failure::Failure;
pub use model::{
    ActionRun, ChoiceRun, Recorded, RecordedRun, explore, explore_choices, property_of, replay,
    replay_choices, replay_run, shrink, shrink_choices,
};
pub use people::{Actor, Grant, Role};
pub use trace::{Action, EnrollTwist, Trace};
pub use world::World;

/// The notable events every bounded run must reach, under tear and under
/// `cargo test` (the random trials, the choice trials and the recorded
/// traces together). A run that never reaches one fails. Each module adds its
/// own labels in `module_required()`.
pub const REQUIRED: &[&str] = &[
    "concurrent-completion",
    "refresh-race",
    "concurrent-approve",
    "lockout-refused",
    "wrong-code",
    "session-too-old",
    "domain-taken",
    "max-devices-reached",
    "response-dropped-after-commit",
    "crash-after-commit",
    "agent-crash-after-persist",
    "duplicate-delivery",
    "healed",
    "check-in",
    "replay-refused",
    "enrolled-self",
    "enrolled-shared",
    "enrollment-disabled",
    "enroll-not-granted",
    "complete-before-handoff",
    "completion-retried",
    "cli-sign-in",
    "cli-list",
    "cli-sign-out",
    "idp-unavailable",
    "idp-refused",
    "session-refreshed",
    "refresh-refused",
    "cross-site-refused",
    "tenant-id-taken",
    "denied-write",
    "denied-approve",
    "restart",
    "sign-out",
    "created-with-secret",
    "created-with-services",
    "grant-refused",
    "cli-account-sign-in",
    "cli-account-denied",
    "cli-account-sign-out",
    "cli-account-token",
    "cli-sign-in-needed",
    "cli-tenant-credential",
];

/// The coverage labels each module requires of a bounded run.
pub fn module_required() -> Vec<&'static str> {
    [
        services::REQUIRED,
        apple::REQUIRED,
        ci::REQUIRED,
        drafts::REQUIRED,
        saml::REQUIRED,
        lifecycle::REQUIRED,
    ]
    .concat()
}
