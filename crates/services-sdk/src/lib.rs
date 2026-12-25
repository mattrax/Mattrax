pub mod connection;
pub mod messages;
pub mod signing;

pub use connection::{
    Connection, ConnectionEffect, ConnectionError, ConnectionEvent, ConnectionState,
};
pub use messages::*;
pub use signing::{SigningError, SigningKey};

pub const CONNECT_PATH: &str = "/services/connect";
pub const KEY_ID_HEADER: &str = "x-mattrax-key-id";
pub const AUTHORIZE_TOKEN_TYPE: &str = "mattrax-authorize+jwt";
