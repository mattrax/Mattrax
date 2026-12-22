//! A deterministic, in-process Mattrax world for system tests.
//!
//! The world runs two to three server replicas on one in-memory depot, with
//! the real router, a virtual clock, seeded entropy and no network. People
//! (`Actor`) take actions; after every step the world checks its properties
//! through the same request path a client uses. A failing trial shrinks to a
//! short trace, which is recorded and replays under `cargo test`.
//!
//! See `plans/refactor/13-testing.md`.

pub mod actions;
mod cli;
mod idp;
mod seams;
pub mod trial;
pub mod world;

pub use actions::{Action, Actor, EnrollTwist, Grant, Role};
pub use trial::{Explored, REPLICAS, Trace, block_on, explore, replay, replay_run, shrink};
pub use world::{Failure, Outcome, World};
