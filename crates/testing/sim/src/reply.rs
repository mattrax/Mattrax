//! Failures a property names, and the replies they are judged by.

use std::fmt;

use mttx_testkit::Credential;
use serde_json::{Value, json};

/// A property that failed, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub property: &'static str,
    pub detail: String,
}

impl Failure {
    pub(crate) fn new(property: &'static str, detail: impl fmt::Display) -> Self {
        Self {
            property,
            detail: detail.to_string(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: {}", self.property, self.detail)
    }
}

/// The authentication a request carries.
#[derive(Clone, Copy)]
pub(crate) enum Auth<'a> {
    /// A session bearer token with a DPoP proof.
    Bearer(&'a Credential),
    /// A browser's session cookie, sent with an `Origin` header.
    Cookie(&'a Credential, &'a str),
}

/// A response: its status and its JSON body (or `null` when it isn't JSON).
#[derive(Clone)]
pub(crate) struct Reply {
    pub status: u16,
    pub headers: http::HeaderMap,
    pub body: Value,
}

impl Reply {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// The error code in the response's JSON body, when it has one.
    pub(crate) fn code(&self) -> Option<&str> {
        self.body.get("code").and_then(Value::as_str)
    }

    /// The value of the cookie `name` this response sets.
    pub(crate) fn cookie(&self, name: &str) -> Option<String> {
        self.headers
            .get_all(http::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|value| {
                let (pair, _) = value.split_once(';').unwrap_or((value, ""));
                let (key, value) = pair.split_once('=')?;
                (key == name && !value.is_empty()).then(|| value.to_owned())
            })
    }
}

/// Whether the server said another request is refreshing the session.
pub(crate) fn refreshing(reply: &Reply) -> bool {
    reply.status == 503 && reply.code() == Some("session-refreshing")
}

/// Whether a handoff decision confirmed it.
pub(crate) fn confirmed(reply: &Reply) -> bool {
    (200..300).contains(&reply.status) && reply.body == json!("confirmed")
}

pub(crate) fn expect(
    reply: &Reply,
    property: &'static str,
    ok: impl Fn(u16) -> bool,
) -> Result<(), Failure> {
    if ok(reply.status) {
        Ok(())
    } else {
        Err(Failure::new(
            property,
            format!("status {} with body {}", reply.status, reply.body),
        ))
    }
}

pub(crate) fn expect_denied(reply: &Reply, property: &'static str) -> Result<(), Failure> {
    expect(reply, property, |status| status == 403 || status == 404)
}

pub(crate) fn expect_code(
    reply: &Reply,
    status: u16,
    code: &str,
    property: &'static str,
) -> Result<(), Failure> {
    if reply.status == status && reply.code() == Some(code) {
        Ok(())
    } else {
        Err(Failure::new(
            property,
            format!(
                "status {} with body {}, expected {status} {code}",
                reply.status, reply.body
            ),
        ))
    }
}
