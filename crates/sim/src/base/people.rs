//! The people in the world, the roles a configuration grants them and the access entries it holds.

use std::sync::OnceLock;

use mttx_domain::Email;
use serde::{Deserialize, Serialize};

/// The people in the world. Each one signs in through the world's people
/// provider (each tenant's `sso`, or `mattrax`) and has their own email on
/// `example.test`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Alice,
    Bob,
    Mallory,
}

impl Actor {
    pub const ALL: [Actor; 3] = [Actor::Alice, Actor::Bob, Actor::Mallory];

    pub fn email(self) -> Email {
        static EMAILS: OnceLock<[Email; 3]> = OnceLock::new();
        EMAILS.get_or_init(|| {
            ["alice", "bob", "mallory"].map(|name| {
                Email::parse(format!("{name}@example.test"))
                    .expect("fixed example addresses are valid")
            })
        })[self as usize]
            .clone()
    }
}

/// A role a configuration grants through the people's provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Administrator,
    SelfEnrollment,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Administrator => "administrator",
            Role::SelfEnrollment => "self-enrollment",
        }
    }
}

/// One access entry of a generated configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub actor: Actor,
    pub role: Role,
}
